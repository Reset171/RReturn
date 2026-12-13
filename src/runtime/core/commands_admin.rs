use super::super::{Game, LanHost};
use super::capture::*;
use super::det_tnt_rng::set_tnt_window_anchor;
use super::disk_persist::*;
use super::policy::*;
use super::restore::*;
use super::restore_client::*;
use super::scrub::*;
use super::scrub_audio::*;
use super::scrub_disk_store::{
    ScrubDiskStats, scrub_disk_clear_all, scrub_disk_limit_bytes, scrub_disk_stats,
    set_scrub_disk_limit_bytes,
};
use super::scrub_hud::scrub_hud_bounds_json;
use super::scrub_perf::*;
use super::scrub_server::*;
use super::scrub_timeline::*;
use super::settings_catalog::UiTab;
use super::settings_ui::{
    request_open_settings_tab, request_open_settings_ui, settings_ui_bounds_json,
};
use super::snapshots::*;
use super::storage::*;
use super::telemetry::*;
use super::types::*;
use super::ui::{save_current_settings, sync_scrub_runtime};
use super::ui_snapshot::*;
use horizon_protocol::{
    packets::play::{self, Clientbound as C},
    text::literal,
};
use std::ops::ControlFlow;

pub fn delete_slot_on_server(game: &mut Game<'_>, slot: &str) -> bool {
    let name = slot.trim();
    if name.is_empty() || name == "default" || !is_valid_slot_name(name) {
        return false;
    }
    discard_or_wait_slot_disk_persist(name);
    clear_slot_disk_region_files(name);
    delete_slot_snapshot(name);
    delete_client_slot_snapshot(name);
    let deleted = delete_disk_slot(&game.world_root, name);
    if deleted {
        with_state_mut(|st| {
            if st.current_slot == name {
                st.current_slot = "default".to_owned();
            }
        });
        api_on_slot_deleted(name);
    }
    deleted
}

pub fn collect_server_slot_snapshot(game: &mut Game<'_>) -> (Vec<SlotUiEntry>, bool, bool) {
    let active = with_state(|st| st.current_slot.clone());
    let mut entries = collect_slot_ui_entries(&game.world_root, &active);
    overlay_pending_slot_ui_entries(&mut entries, &active);
    let mut prewarmed = 0usize;
    for e in &entries {
        if prewarmed >= 2 {
            break;
        }
        if e.exists && get_slot_snapshot_clone(&e.name).is_none() {
            prewarm_fast_chunks_async(slot_dir(&game.world_root, &e.name));
            prewarmed += 1;
        }
    }
    let can_admin = has_level_4_permission(game, None);
    let can_save = has_cheat_permission(game, None);
    (entries, can_admin, can_save)
}

pub fn handle_slot_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    let sub = args.first().copied().unwrap_or("list");
    match sub {
        "list" => {
            flush_and_wait_disk_persists(game);
            let disk_slots = list_disk_slots(&game.world_root);
            serde_json::to_string_pretty(&serde_json::json!({
                "current_slot": with_state(|st| st.current_slot.clone()),
                "slots": disk_slots,
            }))
            .unwrap_or_else(|_| "{}".to_owned())
        }
        "save" => {
            let name = args.get(1).copied().unwrap_or("default");
            if !is_valid_slot_name(name) {
                "[RReturn] Invalid slot name: use 1-32 characters of [A-Za-z0-9_-].".to_owned()
            } else {
                let _guard = ApiSaveReasonGuard::push(rr_api::SaveReason::SlotSave);
                if create_slot_checkpoint_on_server(game, requester, name) {
                    with_state_mut(|st| st.current_slot = name.to_owned());
                    format!("[RReturn] Saved timeline to slot '{}'.", name)
                } else {
                    tr_args("command.rreturn.set.slot_failed", &[name])
                }
            }
        }
        "load" => {
            if !has_level_4_permission(game, requester) {
                return tr("command.rreturn.no_permission");
            }
            let name = args.get(1).copied().unwrap_or("default");
            if !is_valid_slot_name(name) {
                "[RReturn] Invalid slot name: use 1-32 characters of [A-Za-z0-9_-].".to_owned()
            } else {
                let _guard = ApiRollbackCtxGuard::push(rr_api::RollbackReason::SlotLoad, None);
                if rollback_slot_checkpoint_on_server(game, name) {
                    with_state_mut(|st| st.current_slot = name.to_owned());
                    format!("[RReturn] Rolled back to slot '{}'.", name)
                } else {
                    format!("[RReturn] Slot '{}' not found.", name)
                }
            }
        }
        "select" => {
            let name = args.get(1).copied().unwrap_or("default");
            if !is_valid_slot_name(name) {
                "[RReturn] Invalid slot name: use 1-32 characters of [A-Za-z0-9_-].".to_owned()
            } else {
                with_state_mut(|st| st.current_slot = name.to_owned());
                format!("[RReturn] Active slot set to '{}'.", name)
            }
        }
        "delete" => {
            if !has_level_4_permission(game, requester) {
                return tr("command.rreturn.no_permission");
            }
            let name = args.get(1).copied().unwrap_or("");
            if name.is_empty() || name == "default" {
                "[RReturn] Cannot delete default slot.".to_owned()
            } else if !is_valid_slot_name(name) {
                "[RReturn] Invalid slot name: use 1-32 characters of [A-Za-z0-9_-].".to_owned()
            } else if delete_slot_on_server(game, name) {
                format!("[RReturn] Deleted slot '{}'.", name)
            } else {
                format!("[RReturn] Slot '{}' not found.", name)
            }
        }
        _ => "[RReturn] Usage: /rreturn slot <list|save|load|select|delete> [name]".to_owned(),
    }
}

pub fn handle_policy_subcommand(game: &mut Game<'_>, args: &[&str]) -> String {
    let sub = args.first().copied().unwrap_or("get");
    match sub {
        "get" => {
            let pol = with_state(|st| st.policy.to_json());
            serde_json::to_string_pretty(&pol).unwrap_or_else(|_| "{}".to_owned())
        }
        "set" => {
            let key = args.get(1).copied().unwrap_or("");
            let val = match args.get(2).copied().unwrap_or("").to_ascii_lowercase().as_str() {
                "true" | "1" | "on" => Some(true),
                "false" | "0" | "off" => Some(false),
                _ => None,
            };
            if key.is_empty() || val.is_none() {
                return "[RReturn] Usage: /rreturn policy set <field> <true|false>".to_owned();
            }
            let success = with_state_mut(|st| st.policy.set_field(key, val.unwrap()));
            if success {
                save_current_settings(game);
                format!("[RReturn] Policy '{}' set to {}.", key, val.unwrap())
            } else {
                format!("[RReturn] Unknown policy field '{}'.", key)
            }
        }
        "reset" => {
            with_state_mut(|st| st.policy = RollbackPolicy::default());
            save_current_settings(game);
            "[RReturn] Rollback policy reset to deterministic standard (100% rollback).".to_owned()
        }
        _ => "[RReturn] Usage: /rreturn policy <get|set|reset> [field] [value]".to_owned(),
    }
}

pub fn handle_trigger_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    match args.first().copied().unwrap_or("rewind") {
        "rewind" => {
            if !has_level_4_permission(game, requester) {
                return tr("command.rreturn.no_permission");
            }
            let slot = args.get(1).copied().unwrap_or("default");
            if !is_valid_slot_name(slot) {
                "[RReturn] Invalid slot name: use 1-32 characters of [A-Za-z0-9_-].".to_owned()
            } else if rollback_slot_checkpoint_on_server(game, slot) {
                with_state_mut(|st| st.current_slot = slot.to_owned());
                format!("[RReturn] Triggered rewind to slot '{}'.", slot)
            } else {
                format!("[RReturn] Trigger failed: Slot '{}' not found.", slot)
            }
        }
        "checkpoint" | "save" => {
            let slot = args.get(1).copied().unwrap_or("default");
            if !is_valid_slot_name(slot) {
                "[RReturn] Invalid slot name: use 1-32 characters of [A-Za-z0-9_-].".to_owned()
            } else if create_slot_checkpoint_on_server(game, requester, slot) {
                with_state_mut(|st| st.current_slot = slot.to_owned());
                format!("[RReturn] Triggered checkpoint creation for slot '{}'.", slot)
            } else {
                tr_args("command.rreturn.set.slot_failed", &[slot])
            }
        }
        _ => "[RReturn] Usage: /rreturn trigger <rewind|checkpoint> [slot]".to_owned(),
    }
}

fn resolve_anchor_target(game: &Game<'_>, name: Option<&str>, requester: Option<u128>) -> Option<u128> {
    match name {
        Some(n) => game.lan.as_ref().and_then(|h| {
            h.hub
                .guests
                .iter()
                .find(|g| g.name.eq_ignore_ascii_case(n))
                .map(|g| g.uuid)
        }),
        None => requester.or_else(|| {
            game.lan.as_ref().and_then(|h| {
                h.owner
                    .as_ref()
                    .map(|o| o.uuid)
                    .or_else(|| h.hub.guests.iter().find(|g| g.placed).map(|g| g.uuid))
            })
        }),
    }
}

pub fn handle_anchor_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    match args.first().copied().unwrap_or("status") {
        "cooldown" => {
            let seconds = args
                .get(1)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0)
                .max(0);
            with_state_mut(|st| {
                st.anchor.rollback_cooldown_seconds = seconds;
                st.last_rollback_tick = None;
            });
            save_current_settings(game);
            format!("[RReturn] Rollback cooldown set to {} s", seconds)
        }
        "rotate" | "interval" => {
            let seconds = args
                .get(1)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(300)
                .max(10);
            with_state_mut(|st| st.anchor.rotation_seconds = seconds);
            save_current_settings(game);
            format!("[RReturn] Key player rotation interval set to {} s", seconds)
        }
        "pin" => {
            let target = resolve_anchor_target(game, args.get(1).copied(), requester);
            if let Some(uuid) = target {
                let added = with_state_mut(|st| {
                    if !st.anchor.pinned.contains(&uuid) {
                        st.anchor.pinned.push(uuid);
                        true
                    } else {
                        false
                    }
                });
                save_current_settings(game);
                if added {
                    format!("[RReturn] Pinned player {:032x} as key player.", uuid)
                } else {
                    format!("[RReturn] Player {:032x} is already pinned.", uuid)
                }
            } else {
                "[RReturn] Player not found.".to_owned()
            }
        }
        "unpin" => {
            if args.get(1).is_some_and(|s| *s == "all" || *s == "*") {
                with_state_mut(|st| st.anchor.pinned.clear());
                save_current_settings(game);
                return "[RReturn] Cleared all pinned key players.".to_owned();
            }
            let target = resolve_anchor_target(game, args.get(1).copied(), requester);
            if let Some(uuid) = target {
                let removed = with_state_mut(|st| {
                    if let Some(idx) = st.anchor.pinned.iter().position(|u| *u == uuid) {
                        st.anchor.pinned.remove(idx);
                        true
                    } else {
                        false
                    }
                });
                save_current_settings(game);
                if removed {
                    format!("[RReturn] Unpinned player {:032x}.", uuid)
                } else {
                    format!("[RReturn] Player {:032x} was not pinned.", uuid)
                }
            } else {
                "[RReturn] Player not found.".to_owned()
            }
        }
        "clear" => {
            with_state_mut(|st| st.anchor.pinned.clear());
            save_current_settings(game);
            "[RReturn] Cleared all pinned key players.".to_owned()
        }
        "mode" => {
            let mode_str = args.get(1).copied().unwrap_or("manual");
            let mode = AnchorMode::by_id(mode_str);
            with_state_mut(|st| {
                st.anchor.mode = mode;
                if mode == AnchorMode::Manual
                    && st.anchor.pinned.is_empty()
                    && let Some(req) = requester
                {
                    st.anchor.pinned = vec![req];
                }
            });
            save_current_settings(game);
            format!("[RReturn] Key player mode: {}", mode.id())
        }
        _ => report_status(game),
    }
}

fn resolve_player_uuid_and_name(
    game: &Game<'_>,
    token: &str,
    requester: Option<u128>,
) -> Option<(u128, String)> {
    if token.eq_ignore_ascii_case("@s") || token.eq_ignore_ascii_case("self") {
        if let Some(u) = resolve_anchor_target(game, None, requester) {
            let name = game
                .lan
                .as_ref()
                .and_then(|h| h.hub.guests.iter().find(|g| g.uuid == u).map(|g| g.name.clone()))
                .or_else(|| {
                    with_state(|st| {
                        st.online_players
                            .iter()
                            .find(|p| p.uuid == u)
                            .map(|p| p.name.clone())
                    })
                })
                .unwrap_or_default();
            return Some((u, name));
        }
    }
    if let Some(g) = game
        .lan
        .as_ref()
        .and_then(|h| h.hub.guests.iter().find(|g| g.name.eq_ignore_ascii_case(token)))
    {
        return Some((g.uuid, g.name.clone()));
    }
    let clean_hex = token.trim().replace('-', "");
    if clean_hex.len() == 32
        && let Ok(u) = u128::from_str_radix(&clean_hex, 16)
    {
        let name = game
            .lan
            .as_ref()
            .and_then(|h| h.hub.guests.iter().find(|g| g.uuid == u).map(|g| g.name.clone()))
            .or_else(|| {
                with_state(|st| {
                    st.player_overrides
                        .get(&u)
                        .map(|p| p.name.clone())
                        .or_else(|| st.online_players.iter().find(|p| p.uuid == u).map(|p| p.name.clone()))
                })
            })
            .unwrap_or_default();
        return Some((u, name));
    }
    with_state(|st| {
        st.online_players
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(token))
            .map(|p| (p.uuid, p.name.clone()))
            .or_else(|| {
                st.player_overrides
                    .iter()
                    .find(|(_, p)| p.name.eq_ignore_ascii_case(token))
                    .map(|(&u, p)| (u, p.name.clone()))
            })
    })
}

pub fn handle_player_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    let players_now = collect_online_players(game);
    if !players_now.is_empty() {
        with_state_mut(|st| st.online_players = players_now);
    }
    let sub = args.first().copied().unwrap_or("list");
    match sub {
        "list" => {
            let list = with_state(|st| {
                let mut rows = Vec::new();
                for p in &st.online_players {
                    let prof = st.player_overrides.get(&p.uuid);
                    rows.push(serde_json::json!({
                        "uuid": format!("{:032x}", p.uuid),
                        "name": p.name,
                        "online": true,
                        "is_owner": p.is_owner,
                        "rollback": prof.map(|pr| pr.rollback.to_sparse_json()).unwrap_or_else(|| serde_json::json!({})),
                        "scrub": prof.map(|pr| pr.scrub.to_sparse_json()).unwrap_or_else(|| serde_json::json!({})),
                    }));
                }
                for (&uuid, prof) in &st.player_overrides {
                    if st.online_players.iter().any(|p| p.uuid == uuid) {
                        continue;
                    }
                    rows.push(serde_json::json!({
                        "uuid": format!("{:032x}", uuid),
                        "name": prof.name,
                        "online": false,
                        "is_owner": false,
                        "rollback": prof.rollback.to_sparse_json(),
                        "scrub": prof.scrub.to_sparse_json(),
                    }));
                }
                serde_json::Value::Array(rows)
            });
            serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".to_owned())
        }
        "get" => {
            let target_tok = args.get(1).copied().unwrap_or("@s");
            let scope = args.get(2).copied().unwrap_or("rollback").to_ascii_lowercase();
            let Some((uuid, name)) = resolve_player_uuid_and_name(game, target_tok, requester) else {
                return format!("[RReturn] Player '{}' not found.", target_tok);
            };
            let val = with_state(|st| {
                let is_scrub = scope == "scrub";
                let base = if is_scrub { st.scrub_policy } else { st.policy };
                let empty = PlayerPolicyOverrides::default();
                let ov = st
                    .player_overrides
                    .get(&uuid)
                    .map(|p| if is_scrub { &p.scrub } else { &p.rollback })
                    .unwrap_or(&empty);
                serde_json::json!({
                    "uuid": format!("{:032x}", uuid),
                    "name": name,
                    "scope": if is_scrub { "scrub" } else { "rollback" },
                    "data": ov.to_full_json(&base),
                })
            });
            serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned())
        }
        "set" => {
            let target_tok = args.get(1).copied().unwrap_or("");
            let field = args.get(2).copied().unwrap_or("");
            let val_tok = args.get(3).copied().unwrap_or("");
            let scope = args.get(4).copied().unwrap_or("rollback").to_ascii_lowercase();
            if target_tok.is_empty() || field.is_empty() || val_tok.is_empty() {
                return "[RReturn] Usage: /rreturn player set <name|@s> <field|all> <global|true|false> [rollback|scrub|both]".to_owned();
            }
            let Some((uuid, name)) = resolve_player_uuid_and_name(game, target_tok, requester) else {
                return format!("[RReturn] Player '{}' not found.", target_tok);
            };
            let Some(ov_val) = OverrideValue::from_token(val_tok) else {
                return format!("[RReturn] Invalid override '{}': expected global, true, or false.", val_tok);
            };
            let set_rb = scope != "scrub";
            let set_sc = scope == "scrub" || scope == "both" || scope == "all";
            let ok = with_state_mut(|st| {
                let entry = st.player_overrides.entry(uuid).or_insert_with(|| PlayerProfileOverrides {
                    name: name.clone(),
                    ..Default::default()
                });
                if !name.is_empty() {
                    entry.name = name.clone();
                }
                let mut valid = true;
                if field.eq_ignore_ascii_case("all") {
                    if set_rb {
                        entry.rollback.set_all(ov_val);
                    }
                    if set_sc {
                        entry.scrub.set_all(ov_val);
                    }
                } else {
                    if set_rb {
                        valid &= entry.rollback.set(field, ov_val);
                    }
                    if set_sc {
                        valid &= entry.scrub.set(field, ov_val);
                    }
                }
                if entry.is_empty() {
                    st.player_overrides.remove(&uuid);
                }
                valid
            });
            if !ok {
                return format!("[RReturn] Unknown player policy field '{}'.", field);
            }
            save_current_settings(game);
            format!(
                "[RReturn] Player '{}' ({}) override '{}' set cleanly.",
                if name.is_empty() { target_tok } else { &name },
                scope,
                field
            )
        }
        "reset" => {
            let target_tok = args.get(1).copied().unwrap_or("all");
            let scope = args.get(2).copied().unwrap_or("both").to_ascii_lowercase();
            if target_tok == "all" || target_tok == "*" {
                with_state_mut(|st| {
                    if scope == "both" || scope == "all" {
                        st.player_overrides.clear();
                    } else {
                        for p in st.player_overrides.values_mut() {
                            if scope == "scrub" {
                                p.scrub.set_all(OverrideValue::Global);
                            } else {
                                p.rollback.set_all(OverrideValue::Global);
                            }
                        }
                        st.player_overrides.retain(|_, p| !p.is_empty());
                    }
                });
                save_current_settings(game);
                return "[RReturn] Player policy overrides cleared to global.".to_owned();
            }
            let Some((uuid, name)) = resolve_player_uuid_and_name(game, target_tok, requester) else {
                return format!("[RReturn] Player '{}' not found.", target_tok);
            };
            with_state_mut(|st| {
                if let Some(p) = st.player_overrides.get_mut(&uuid) {
                    if scope != "scrub" {
                        p.rollback.set_all(OverrideValue::Global);
                    }
                    if scope == "scrub" || scope == "both" || scope == "all" {
                        p.scrub.set_all(OverrideValue::Global);
                    }
                    if p.is_empty() {
                        st.player_overrides.remove(&uuid);
                    }
                }
            });
            save_current_settings(game);
            format!(
                "[RReturn] Cleared overrides for player '{}'.",
                if name.is_empty() { target_tok } else { &name }
            )
        }
        _ => "[RReturn] Usage: /rreturn player <list|get|set|reset> ...".to_owned(),
    }
}

pub fn handle_autosave_subcommand(game: &mut Game<'_>, args: &[&str]) -> String {
    match args.first().copied().unwrap_or("status") {
        "on" | "interval" => {
            let sec = args.get(1).and_then(|s| s.parse::<i32>().ok());
            with_state_mut(|st| {
                st.auto_save = true;
                st.adaptive_mode = false;
                if let Some(s) = sec {
                    st.fixed_interval_sec = s.max(5);
                }
                st.current_interval_ticks = i64::from(st.fixed_interval_sec) * 20;
            });
            save_current_settings(game);
            "[RReturn] Interval auto-save enabled.".to_owned()
        }
        "adaptive" => {
            let sec = args.get(1).and_then(|s| s.parse::<i32>().ok());
            with_state_mut(|st| {
                st.auto_save = true;
                st.adaptive_mode = true;
                if let Some(s) = sec {
                    st.adaptive_interval_sec = s.max(60);
                }
            });
            save_current_settings(game);
            "[RReturn] Adaptive auto-save enabled.".to_owned()
        }
        "off" => {
            with_state_mut(|st| st.auto_save = false);
            save_current_settings(game);
            "[RReturn] Auto-save disabled.".to_owned()
        }
        _ => with_state(|st| {
            format!(
                "[RReturn] Auto-save: {} | adaptive: {} | interval: {}s",
                st.auto_save, st.adaptive_mode, st.fixed_interval_sec
            )
        }),
    }
}

pub fn handle_tnt_window_subcommand(game: &mut Game<'_>, args: &[&str]) -> String {
    let Some(arg) = args.first().copied() else {
        let sec = with_state(|st| st.tnt_rng_window_sec);
        return format!("[RReturn] TNT RNG window: {}s", sec);
    };
    let next_sec = match arg {
        "off" | "disable" | "false" | "0" => Some(0),
        "status" => {
            let sec = with_state(|st| st.tnt_rng_window_sec);
            return format!("[RReturn] TNT RNG window: {}s", sec);
        }
        raw => raw.parse::<i32>().ok().map(|v| v.clamp(0, 10)),
    };
    let Some(sec) = next_sec else {
        return "[RReturn] Usage: /rreturn tnt_window <0..10|off|status>".to_owned();
    };
    with_state_mut(|st| {
        st.tnt_rng_window_sec = sec;
        sync_scrub_atomics_from_state(st);
    });
    set_tnt_window_anchor(game.world.game_time);
    save_current_settings(game);
    format!("[RReturn] TNT RNG window set to {}s.", sec)
}
