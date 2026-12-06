use super::super::{Game, LanHost};
use super::capture::*;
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

pub fn execute_rreturn_command(
    game: &mut Game<'_>,
    requester: Option<u128>,
    command: &str,
) -> Vec<String> {
    let words: Vec<&str> = command.split_whitespace().collect();
    let sub = words.get(1).copied().unwrap_or("status");
    let reply = match sub {
        "json" => report_status_json(game),
        "status" => {
            if words.get(2).copied() == Some("--json") {
                report_status_json(game)
            } else {
                report_status(game)
            }
        }
        "set" | "save" => {
            let slot = words.get(2).copied().unwrap_or("default");
            if !is_valid_slot_name(slot) {
                "[RReturn] Invalid slot name: use 1-32 characters of [A-Za-z0-9_-].".to_owned()
            } else if create_slot_checkpoint_on_server(game, requester, slot) {
                with_state_mut(|st| st.current_slot = slot.to_owned());
                tr_args("command.rreturn.set.slot_success", &[slot])
            } else {
                tr_args("command.rreturn.set.slot_failed", &[slot])
            }
        }
        "load" | "rollback" => {
            if !has_level_4_permission(game, requester) {
                tr("command.rreturn.no_permission")
            } else {
                let slot = words.get(2).copied().unwrap_or("default");
                if !is_valid_slot_name(slot) {
                    "[RReturn] Invalid slot name: use 1-32 characters of [A-Za-z0-9_-].".to_owned()
                } else if rollback_slot_checkpoint_on_server(game, slot) {
                    with_state_mut(|st| st.current_slot = slot.to_owned());
                    tr_args(
                        "command.rreturn.load.slot_success",
                        &[slot, &game.world.game_time.to_string()],
                    )
                } else {
                    tr_args("command.rreturn.load.slot_failed", &[slot])
                }
            }
        }
        "slot" | "slots" => handle_slot_subcommand(game, &words[2..], requester),
        "policy" => handle_policy_subcommand(game, &words[2..]),
        "metrics" => report_metrics_json(game),
        "rewind" => {
            if !has_level_4_permission(game, requester) {
                tr("command.rreturn.no_permission")
            } else {
                let slot = words.get(2).copied().unwrap_or("default");
                if !is_valid_slot_name(slot) {
                    "[RReturn] Invalid slot name: use 1-32 characters of [A-Za-z0-9_-].".to_owned()
                } else if rollback_slot_checkpoint_on_server(game, slot) {
                    format!("[RReturn] Immediate rewind executed to slot '{}'.", slot)
                } else {
                    format!("[RReturn] Rewind failed: Slot '{}' not found.", slot)
                }
            }
        }
        "trigger" => handle_trigger_subcommand(game, &words[2..], requester),
        "scrub" => handle_scrub_subcommand(game, &words[2..], requester),
        "perf" => {
            if words.get(2).copied() == Some("reset") {
                reset_perf();
                "[RReturn] Performance metrics reset.".to_owned()
            } else if words.get(2).copied() == Some("json") {
                get_perf_report_json()
            } else {
                get_perf_report_tree()
            }
        }
        "purge_memory" => {
            flush_and_wait_disk_persists(game);
            clear_all_slots();
            clear_client_snapshots();
            "[RReturn] In-memory snapshots cleared.".to_owned()
        }
        "anchor" => handle_anchor_subcommand(game, &words[2..], requester),
        "player" | "players" => handle_player_subcommand(game, &words[2..], requester),
        "death" | "death_rollback" | "return_on_death" => {
            let mode = words.get(2).copied().unwrap_or("status");
            match mode {
                "on" | "enable" | "true" | "1" => {
                    with_state_mut(|st| st.death_rollback = true);
                    save_current_settings(game);
                    let state_str = tr("ui.rreturn.on");
                    tr_args("command.rreturn.death.status", &[&state_str])
                }
                "off" | "disable" | "false" | "0" => {
                    with_state_mut(|st| st.death_rollback = false);
                    save_current_settings(game);
                    let state_str = tr("ui.rreturn.off");
                    tr_args("command.rreturn.death.status", &[&state_str])
                }
                "toggle" => {
                    let val = with_state_mut(|st| {
                        st.death_rollback = !st.death_rollback;
                        st.death_rollback
                    });
                    save_current_settings(game);
                    let state_str = if val { tr("ui.rreturn.on") } else { tr("ui.rreturn.off") };
                    tr_args("command.rreturn.death.status", &[&state_str])
                }
                _ => {
                    let val = with_state(|st| st.death_rollback);
                    let state_str = if val { tr("ui.rreturn.on") } else { tr("ui.rreturn.off") };
                    tr_args("command.rreturn.death.status", &[&state_str])
                }
            }
        }
        "autosave" => handle_autosave_subcommand(game, &words[2..]),
        "bench" | "benchmark" => handle_bench_subcommand(game, &words[2..], requester),
        "hitboxes" | "f3" => {
            let mode = words.get(2).copied();
            let val = match mode {
                Some("on" | "true" | "1") => true,
                Some("off" | "false" | "0") => false,
                _ => with_state(|st| !st.f3_loop_hitboxes),
            };
            with_state_mut(|st| st.f3_loop_hitboxes = val);
            save_current_settings(game);
            let state_str = if val {
                tr("ui.rreturn.on")
            } else {
                tr("ui.rreturn.off")
            };
            tr_args("command.rreturn.f3.status", &[&state_str])
        }
        "dev" => {
            let mode = words.get(2).copied();
            let val = match mode {
                Some("on" | "true" | "1") => true,
                Some("off" | "false" | "0") => false,
                _ => with_state(|st| !st.dev_mode),
            };
            with_state_mut(|st| st.dev_mode = val);
            save_current_settings(game);
            let state_str = if val {
                tr("ui.rreturn.on")
            } else {
                tr("ui.rreturn.off")
            };
            tr_args("command.rreturn.dev.status", &[&state_str])
        }
        "ui" | "settings" | "config" | "menu" => {
            match words.get(2).copied() {
                Some("bounds") => settings_ui_bounds_json(),
                Some("rollback") => {
                    request_open_settings_tab(game, Some(UiTab::Rollback));
                    tr("command.rreturn.ui.opened")
                }
                Some("scrub") => {
                    request_open_settings_tab(game, Some(UiTab::Scrub));
                    tr("command.rreturn.ui.opened")
                }
                Some("players" | "anchors") => {
                    request_open_settings_tab(game, Some(UiTab::Players));
                    tr("command.rreturn.ui.opened")
                }
                Some("system") => {
                    request_open_settings_tab(game, Some(UiTab::System));
                    tr("command.rreturn.ui.opened")
                }
                _ => {
                    request_open_settings_ui(game);
                    tr("command.rreturn.ui.opened")
                }
            }
        }
        _ => "[RReturn] Usage: /rreturn <set|load|json|status|slot|policy|metrics|anchor|death|autosave|scrub|settings|bench|f3|dev>".to_owned(),
    };
    vec![reply]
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
            } else if create_slot_checkpoint_on_server(game, requester, name) {
                with_state_mut(|st| st.current_slot = name.to_owned());
                format!("[RReturn] Saved timeline to slot '{}'.", name)
            } else {
                tr_args("command.rreturn.set.slot_failed", &[name])
            }
        }
        "load" => {
            if !has_level_4_permission(game, requester) {
                return tr("command.rreturn.no_permission");
            }
            let name = args.get(1).copied().unwrap_or("default");
            if !is_valid_slot_name(name) {
                "[RReturn] Invalid slot name: use 1-32 characters of [A-Za-z0-9_-].".to_owned()
            } else if rollback_slot_checkpoint_on_server(game, name) {
                with_state_mut(|st| st.current_slot = name.to_owned());
                format!("[RReturn] Rolled back to slot '{}'.", name)
            } else {
                format!("[RReturn] Slot '{}' not found.", name)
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
            } else {
                flush_and_wait_disk_persists(game);
                clear_slot_disk_region_files(name);
                delete_slot_snapshot(name);
                delete_client_slot_snapshot(name);
                let deleted = delete_disk_slot(&game.world_root, name);
                if deleted {
                    format!("[RReturn] Deleted slot '{}'.", name)
                } else {
                    format!("[RReturn] Slot '{}' not found.", name)
                }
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

fn command_save_slot(trimmed: &str) -> Option<&str> {
    let mut it = trimmed.split_whitespace();
    if it.next()? != "rreturn" {
        return None;
    }
    match it.next()? {
        "set" | "save" => {
            let slot = it.next().unwrap_or("default");
            is_valid_slot_name(slot).then_some(slot)
        }
        "slot" | "slots" if it.next() == Some("save") => {
            let slot = it.next().unwrap_or("default");
            is_valid_slot_name(slot).then_some(slot)
        }
        "trigger" if matches!(it.next(), Some("checkpoint" | "save")) => {
            let slot = it.next().unwrap_or("default");
            is_valid_slot_name(slot).then_some(slot)
        }
        _ => None,
    }
}

fn command_load_slot(trimmed: &str) -> Option<&str> {
    let mut it = trimmed.split_whitespace();
    if it.next()? != "rreturn" {
        return None;
    }
    match it.next()? {
        "load" | "rollback" | "rewind" => {
            let slot = it.next().unwrap_or("default");
            is_valid_slot_name(slot).then_some(slot)
        }
        "slot" | "slots" if it.next() == Some("load") => {
            let slot = it.next().unwrap_or("default");
            is_valid_slot_name(slot).then_some(slot)
        }
        "trigger" if it.next() == Some("rewind") => {
            let slot = it.next().unwrap_or("default");
            is_valid_slot_name(slot).then_some(slot)
        }
        _ => None,
    }
}

pub fn handle_client_command(game: &mut Game<'_>, command: &str, ran: &mut bool) {
    let trimmed = command.trim().trim_start_matches('/');
    let Some(first) = trimmed.split_whitespace().next() else {
        return;
    };
    if first != "rreturn" {
        return;
    }
    *ran = true;

    let is_dev_cmd = trimmed.starts_with("rreturn dev");

    if matches!(
        trimmed.split_whitespace().nth(1),
        Some("ui" | "settings" | "config" | "menu")
    ) {
        match trimmed.split_whitespace().nth(2) {
            Some("bounds") => {
                let bounds = settings_ui_bounds_json();
                mark_telemetry_chat_text(&bounds);
                game.native_chat(&bounds);
            }
            Some("state") => {
                let json = serde_json::to_string(&ui_state_json(game))
                    .unwrap_or_else(|_| "{}".to_owned());
                mark_telemetry_chat_text(&json);
                game.native_chat(&json);
            }
            Some("scrub_hud") | Some("hud") => {
                let json = scrub_hud_bounds_json();
                mark_telemetry_chat_text(&json);
                game.native_chat(&json);
            }
            Some("rollback") => {
                request_open_settings_tab(game, Some(UiTab::Rollback));
                mod_chat(game, &tr("command.rreturn.ui.opened"));
            }
            Some("scrub") => {
                request_open_settings_tab(game, Some(UiTab::Scrub));
                mod_chat(game, &tr("command.rreturn.ui.opened"));
            }
            Some("players" | "anchors") => {
                request_open_settings_tab(game, Some(UiTab::Players));
                mod_chat(game, &tr("command.rreturn.ui.opened"));
            }
            Some("system") => {
                request_open_settings_tab(game, Some(UiTab::System));
                mod_chat(game, &tr("command.rreturn.ui.opened"));
            }
            _ => {
                request_open_settings_ui(game);
                mod_chat(game, &tr("command.rreturn.ui.opened"));
            }
        }
        return;
    }

    if trimmed.starts_with("rreturn scrub") {
        let permitted = has_level_4_permission(game, None);
        if !permitted {
            mod_chat(game, &tr("command.rreturn.no_permission"));
            return;
        }
        let lines = execute_rreturn_command(game, None, trimmed);
        for line in lines {
            mod_chat(game, &line);
        }
        return;
    }

    let is_rollback = trimmed == "rreturn load"
        || trimmed.starts_with("rreturn load ")
        || trimmed == "rreturn rollback"
        || trimmed.starts_with("rreturn rollback ")
        || trimmed == "rreturn rewind"
        || trimmed.starts_with("rreturn rewind ")
        || trimmed.starts_with("rreturn slot load ")
        || trimmed.starts_with("rreturn trigger rewind");
    let ui_save = command_save_slot(trimmed).map(|s| (s.to_owned(), capture_client_ui_snapshot(game)));
    let is_bench_telemetry = is_bench_telemetry_command(trimmed);
    let is_telemetry_output = is_telemetry_output_command(trimmed);
    let needs_level_4 = is_rollback
        || trimmed == "rreturn slot delete"
        || trimmed.starts_with("rreturn slot delete ")
        || trimmed == "rreturn slots delete"
        || trimmed.starts_with("rreturn slots delete ")
        || trimmed.starts_with("rreturn bench run")
        || trimmed.starts_with("rreturn benchmark run")
        || trimmed == "rreturn dev"
        || trimmed.starts_with("rreturn dev ");
    let cmd_owned = trimmed.to_owned();
    let t_e2e = std::time::Instant::now();
    let pre_cursor = ui_save.as_ref().map(|_| {
        (
            game.world.chunks.touch_cursor(),
            game.world.chunks.membership_revision(),
        )
    });
    let rollback_plan = if is_rollback {
        let expected_slot = command_load_slot(trimmed)
            .map(str::to_owned)
            .unwrap_or_else(|| with_state(|st| st.current_slot.clone()));
        let preloaded_ui = get_cached_client_ui_slot(&expected_slot);
        let local_policy = resolve_local_client_policy(game, false);
        Some((expected_slot, preloaded_ui, local_policy))
    } else {
        None
    };
    if let Some(server) = &game.integrated {
        let t_ipc = std::time::Instant::now();
        let call_res = server.call(move |srv| {
            let root = srv.world_root.clone();
            let permitted = if needs_level_4 {
                has_level_4_permission(srv, None)
            } else {
                has_cheat_permission(srv, None)
            };
            if !permitted {
                return (
                    false,
                    root,
                    vec![tr("command.rreturn.no_permission")],
                    false,
                    String::new(),
                    None,
                );
            }
            let epoch_before = get_rollback_epoch();
            let lines = execute_rreturn_command(srv, None, &cmd_owned);
            let did_rollback = is_rollback && get_rollback_epoch() != epoch_before;
            if let Some((expected_slot, preloaded_ui, local_policy)) = rollback_plan
                && did_rollback
            {
                let preopened =
                    preopen_client_ui_on_server(srv, &expected_slot, preloaded_ui, &local_policy);
                (true, root, lines, true, expected_slot, Some(preopened))
            } else {
                (true, root, lines, false, String::new(), None)
            }
        });
        let ipc_call_ns = t_ipc.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        if let Some((allowed, srv_root, lines, did_rollback, actual_slot, preopened)) = call_res {
            set_active_ui_world_root(&srv_root);
            if allowed {
                if let Some((slot_name, ui_snap)) = ui_save
                    && !lines.iter().any(|l| {
                        l.contains("Failed")
                            || l.contains("Не удалось")
                            || l.contains("Invalid")
                            || l.contains("permission")
                            || l.contains("прав")
                    })
                {
                    if let Some(cur) = pre_cursor {
                        record_client_slot_cursor(&slot_name, game.dim, cur);
                    }
                    let t_ui = std::time::Instant::now();
                    save_client_ui_slot(&srv_root, &slot_name, ui_snap);
                    let ui_ns = t_ui.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                    let total_ns = t_e2e.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                    with_state_mut(|st| {
                        let server_ns = st
                            .last_save_benchmark
                            .as_ref()
                            .map(|b| b.total_ns)
                            .unwrap_or(0);
                        if let Some(ref mut sb) = st.last_save_benchmark {
                            sb.client_ui_ns = ui_ns;
                        }
                        st.last_save_e2e_benchmark = Some(EndToEndBenchmark {
                            total_ns,
                            ipc_call_ns,
                            server_ns,
                            client_ns: ui_ns,
                            total_ms: total_ns as f64 / 1_000_000.0,
                        });
                    });
                    server.post(|srv| dispatch_pending_disk_persists(srv));
                }
                if did_rollback {
                    let t_cli = std::time::Instant::now();
                    close_client_container_local(game);
                    game.screen = super::super::Screen::Playing;
                    apply_client_rollback_with_ui_preopened(
                        game,
                        &actual_slot,
                        true,
                        true,
                        preopened,
                    );
                    let client_ns = t_cli.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                    let total_ns = t_e2e.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                    with_state_mut(|st| {
                        let server_ns = st.last_benchmark.as_ref().map(|b| b.total_ns).unwrap_or(0);
                        st.last_load_e2e_benchmark = Some(EndToEndBenchmark {
                            total_ns,
                            ipc_call_ns,
                            server_ns,
                            client_ns,
                            total_ms: total_ns as f64 / 1_000_000.0,
                        });
                    });
                }
            }
            for line in lines {
                if is_telemetry_output {
                    mark_telemetry_chat_text(&line);
                }
                if is_dev_cmd || is_bench_telemetry {
                    game.native_chat(&line);
                } else {
                    mod_chat(game, &line);
                }
            }
        }
    } else {
        let permitted = if needs_level_4 {
            has_level_4_permission(game, None)
        } else {
            has_cheat_permission(game, None)
        };
        if !permitted {
            if is_dev_cmd {
                game.native_chat(&tr("command.rreturn.no_permission"));
            } else {
                mod_chat(game, &tr("command.rreturn.no_permission"));
            }
            return;
        }
        if is_rollback {
            close_client_container_local(game);
            game.screen = super::super::Screen::Playing;
        }
        let lines = execute_rreturn_command(game, None, &cmd_owned);
        if let Some((slot_name, ui_snap)) = ui_save
            && !lines.iter().any(|l| {
                l.contains("Failed")
                    || l.contains("Не удалось")
                    || l.contains("Invalid")
                    || l.contains("permission")
                    || l.contains("прав")
            })
        {
            let root = resolve_ui_world_root(&game.world_root);
            save_client_ui_slot(&root, &slot_name, ui_snap);
        }
        if is_rollback {
            let slot = with_state(|st| st.current_slot.clone());
            apply_client_rollback_with_ui(game, &slot, true);
        }
        for line in lines {
            if is_telemetry_output {
                mark_telemetry_chat_text(&line);
            }
            if is_dev_cmd || is_bench_telemetry {
                game.native_chat(&line);
            } else {
                mod_chat(game, &line);
            }
        }
    }
}

fn is_bench_telemetry_command(trimmed: &str) -> bool {
    trimmed.starts_with("rreturn bench --json")
        || trimmed.starts_with("rreturn benchmark --json")
        || trimmed.starts_with("rreturn bench json")
        || trimmed.starts_with("rreturn bench run")
        || trimmed.starts_with("rreturn benchmark run")
}

fn is_telemetry_output_command(trimmed: &str) -> bool {
    is_bench_telemetry_command(trimmed)
        || trimmed == "rreturn json"
        || trimmed.starts_with("rreturn json ")
        || trimmed == "rreturn status --json"
        || trimmed == "rreturn status json"
        || trimmed == "rreturn metrics"
        || trimmed.starts_with("rreturn metrics ")
        || trimmed == "rreturn perf json"
        || trimmed == "rreturn perf --json"
        || matches!(
            trimmed,
            "rreturn slots" | "rreturn slot" | "rreturn slots list" | "rreturn slot list"
        )
}

pub fn intercept_owner_console_command(
    game: &mut Game<'_>,
    command: &str,
) -> ControlFlow<Vec<String>> {
    let trimmed = command.trim().trim_start_matches('/');
    if trimmed.split_whitespace().next() != Some("rreturn") {
        return ControlFlow::Continue(());
    }
    let owner = game.serving.as_ref().map(|s| s.owner);
    let epoch_before = get_rollback_epoch();
    let lines = execute_rreturn_command(game, owner, trimmed);
    let epoch_after = get_rollback_epoch();
    if epoch_after != epoch_before && game.serving() {
        let slot = with_state(|st| st.current_slot.clone());
        let owner_policy = resolve_local_client_policy(game, false);
        let pre = preopen_client_ui_on_server(game, &slot, None, &owner_policy);
        store_pending_preopened_ui(epoch_after, slot, pre);
    }
    let is_dev_cmd = trimmed.starts_with("rreturn dev");
    let is_telemetry_output = is_telemetry_output_command(trimmed);
    let should_send = with_state(|st| st.dev_mode) || is_dev_cmd;
    if let Some(host) = &game.lan
        && let Some(owner_uuid) = owner
        && let Some(g) = host.hub.guests.iter().find(|g| g.uuid == owner_uuid)
    {
        if should_send {
            for line in &lines {
                if is_telemetry_output {
                    mark_telemetry_chat_text(line);
                }
                g.send(&C::SystemChat(play::SystemChat {
                    content: literal(line),
                    overlay: false,
                }));
            }
        }
    }
    ControlFlow::Break(lines)
}

fn handle_scrub_subcommand(game: &mut Game<'_>, args: &[&str], requester: Option<u128>) -> String {
    if !has_level_4_permission(game, requester) {
        return tr("command.rreturn.no_permission");
    }
    let sub = args.first().copied().unwrap_or("status");
    match sub {
        "on" | "enable" | "1" | "true" => {
            sync_scrub_runtime(game, true);
            save_current_settings(game);
            let state_str = tr("ui.rreturn.on");
            tr_args("command.rreturn.scrub.status", &[&state_str])
        }
        "off" | "disable" | "0" | "false" => {
            sync_scrub_runtime(game, false);
            save_current_settings(game);
            let state_str = tr("ui.rreturn.off");
            tr_args("command.rreturn.scrub.status", &[&state_str])
        }
        "toggle" => {
            let next = with_state(|st| !st.scrub_enabled);
            sync_scrub_runtime(game, next);
            save_current_settings(game);
            let state_str = if next {
                tr("ui.rreturn.on")
            } else {
                tr("ui.rreturn.off")
            };
            tr_args("command.rreturn.scrub.status", &[&state_str])
        }
        "start" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            start_scrub(game);
            "[RReturn] Scrub mode started. Rotate mouse wheel to rewind/advance.".to_owned()
        }
        "step" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            let val: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(-1.0);
            apply_scrub_step_command(val);
            snap_scrub_time_to_target();
            on_frame_render_pre(game, 0.0, 0.0);
            if let Some((curr, min_t, max_t)) = get_scrub_info() {
                format!("[RReturn] Scrub cursor at tick {:.2} (range: {}..{})", curr, min_t, max_t)
            } else {
                "[RReturn] Scrub mode not active.".to_owned()
            }
        }
        "play" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            if !is_scrubbing() {
                start_scrub(game);
            }
            let speed: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(-1.0);
            set_scrub_playback_speed(speed);
            format!("[RReturn] Scrub playback speed set to {:.2}x.", get_scrub_playback_speed())
        }
        "pause" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            set_scrub_playback_speed(0.0);
            "[RReturn] Scrub playback paused.".to_owned()
        }
        "commit" => {
            commit_scrub(game);
            "[RReturn] Scrub committed.".to_owned()
        }
        "cancel" => {
            cancel_scrub(game);
            "[RReturn] Scrub cancelled.".to_owned()
        }
        "continuity" => {
            let json = report_scrub_continuity_json(game);
            mark_telemetry_chat_text(&json);
            json
        }
        "continuity_commit" => {
            let json = last_commit_continuity_json();
            mark_telemetry_chat_text(&json);
            json
        }
        "clear" => {
            if is_scrubbing() {
                cancel_scrub(game);
            }
            with_scrub_ring_mut(|r| r.clear());
            if let Some(ref srv) = game.integrated {
                srv.call(|_| clear_server_scrub());
            } else {
                clear_server_scrub();
            }
            scrub_disk_clear_all();
            clear_reverse_audio_cache();
            "[RReturn] Cleared scrub memory and disk archive.".to_owned()
        }
        "disk_limit" => {
            match args.get(1).copied() {
                Some("default" | "reset") => {
                    clear_scrub_disk_limit_kb_override();
                    with_state_mut(|st| {
                        st.scrub_disk_limit_mb = DEFAULT_SCRUB_DISK_LIMIT_MB;
                        sync_scrub_atomics_from_state(st);
                    });
                    save_current_settings(game);
                    format!(
                        "[RReturn] Scrub disk limit reset to default {} MB ({} bytes).",
                        DEFAULT_SCRUB_DISK_LIMIT_MB,
                        scrub_disk_limit_bytes()
                    )
                }
                Some(raw) => {
                    if let Ok(mb) = raw.parse::<i32>() {
                        let clamped = mb.clamp(256, 32768);
                        clear_scrub_disk_limit_kb_override();
                        with_state_mut(|st| {
                            st.scrub_disk_limit_mb = clamped;
                            sync_scrub_atomics_from_state(st);
                        });
                        set_scrub_disk_limit_bytes(clamped as u64 * 1024 * 1024);
                        save_current_settings(game);
                        format!(
                            "[RReturn] Scrub disk limit set to {} MB ({} bytes).",
                            clamped,
                            scrub_disk_limit_bytes()
                        )
                    } else {
                        "[RReturn] Usage: /rreturn scrub disk_limit <256..32768|default>".to_owned()
                    }
                }
                None => {
                    let mb = with_state(|st| st.scrub_disk_limit_mb);
                    format!(
                        "[RReturn] Scrub disk limit: {} MB ({} bytes).",
                        mb,
                        scrub_disk_limit_bytes()
                    )
                }
            }
        }
        "disk_limit_kb" => {
            match args.get(1).copied() {
                Some("clear" | "reset" | "off") => {
                    clear_scrub_disk_limit_kb_override();
                    let mb = with_state(|st| st.scrub_disk_limit_mb.clamp(256, 32768) as u64);
                    set_scrub_disk_limit_bytes(mb * 1024 * 1024);
                    format!(
                        "[RReturn] Scrub disk limit KB override cleared (now {} MB / {} bytes).",
                        mb,
                        scrub_disk_limit_bytes()
                    )
                }
                Some(raw) => {
                    if let Ok(kb) = raw.parse::<u64>() {
                        set_scrub_disk_limit_kb_override(kb);
                        format!(
                            "[RReturn] Scrub disk limit KB override set to {} KB ({} bytes).",
                            kb.max(4),
                            scrub_disk_limit_bytes()
                        )
                    } else {
                        "[RReturn] Usage: /rreturn scrub disk_limit_kb <kb|clear>".to_owned()
                    }
                }
                None => format!(
                    "[RReturn] Scrub disk limit bytes: {}.",
                    scrub_disk_limit_bytes()
                ),
            }
        }
        "history_seconds" | "history" => {
            if let Some(val) = args.get(1).and_then(|s| s.parse::<i32>().ok()) {
                let clamped = val.clamp(30, 1200);
                with_state_mut(|st| {
                    st.scrub_history_seconds = clamped;
                    sync_scrub_atomics_from_state(st);
                });
                save_current_settings(game);
                format!("[RReturn] Scrub RAM history set to {}s.", clamped)
            } else {
                let cur = with_state(|st| st.scrub_history_seconds);
                format!("[RReturn] Scrub RAM history: {}s (range: 30..1200).", cur)
            }
        }
        "status" => {
            let enabled = with_state(|st| st.scrub_enabled);
            let swinging = game.swing.current.is_some();
            let swing_anim = game.swing.animation;
            let p_count = game.particle_count();
            let (s_count, last_sound_vol, last_sound_pitch) = with_scrub_ring(|r| {
                let total: usize = r.frames.iter().map(|f| f.sounds.len()).sum();
                let last = r
                    .frames
                    .iter()
                    .rev()
                    .find_map(|f| f.sounds.last())
                    .map(|s| (s.volume, s.pitch))
                    .unwrap_or((0.0, 0.0));
                (total, last.0, last.1)
            });
            let (tape_frames, tape_voices, tape_rms, tape_dir) = scrub_audio_tape_telemetry();
            let (premat_cached_tick, premat_cache_hits) = scrub_premat_telemetry();
            let preview_cache_hits = scrub_preview_cache_hits();
            let (pool_mobs, pool_ents) = with_scrub_ring(|r| r.entity_pool.pool_live_counts());
            let dropped_max_count = game
                .dropped
                .iter()
                .map(|d| d.stack.count)
                .max()
                .unwrap_or(0);
            let fov = game.view.fov_modifier;
            let walk_dist = game.avatar.walk_dist;
            let day_time = game.world.day_time;
            let rain_level = game.world.weather.rain_level.1;
            let (srv_range, ram_srv_range) = if let Some(server) = &game.integrated {
                server
                    .call(|_| (server_scrub_time_range(), server_scrub_ram_time_range()))
                    .unwrap_or((None, None))
            } else {
                (server_scrub_time_range(), server_scrub_ram_time_range())
            };
            let srv_range = srv_range.unwrap_or((0, 0));
            let disk_st = scrub_disk_stats();
            let disk_limit_mb = with_state(|st| st.scrub_disk_limit_mb);
            let ram_c_range = with_scrub_ring(|r| r.ram_time_range());
            let disk_fields = format_scrub_status_disk_fields(
                &disk_st,
                disk_limit_mb,
                ram_c_range,
                ram_srv_range,
            );
            let playback_speed = get_scrub_playback_speed();
            let render_gt = game.world.game_time;
            let tex_ticks = game.texture_ticks;
            let temp_chunks = preview_temp_chunks_count();
            let eye_h = game.view.eye_height;
            let portal_fx = game.screen_fx.portal;
            let nausea_fx = game.screen_fx.nausea;
            let bolts_n = game.bolts.len();
            let pickups_n = game.pickups.live.len();
            let effects_n = game.potions.effects.list.len();
            let has_title = game.titles.time > 0 || game.titles.overlay_time > 0;
            if let Some((curr, min_t, max_t)) = get_scrub_info() {
                format!(
                    r#"{{"enabled":{},"active":true,"current_time":{:.2},"min_tick":{},"anchor_tick":{},"playback_speed":{:.2},"render_game_time":{},"texture_ticks":{},"preview_temp_chunks":{},"eye_height":{:.3},"portal_fx":{:.3},"nausea_fx":{:.3},"bolts":{},"pickups":{},"effects_count":{},"has_title":{},"audio_tape_frames":{},"audio_tape_voices":{},"audio_tape_rms":{:.4},"audio_tape_dir":{},"last_sound_vol":{:.2},"last_sound_pitch":{:.2},"premat_cached_tick":{},"premat_cache_hits":{},"preview_cache_hits":{},"pool_mobs":{},"pool_ents":{},"dropped_max_count":{},"server_min_tick":{},"server_max_tick":{},"day_time":{},"rain_level":{:.3},"swinging":{},"swing_anim":{:.2},"particles":{},"sounds":{},"fov_modifier":{:.3},"walk_dist":{:.3},{}}}"#,
                    enabled, curr, min_t, max_t, playback_speed, render_gt, tex_ticks, temp_chunks, eye_h, portal_fx, nausea_fx, bolts_n, pickups_n, effects_n, has_title, tape_frames, tape_voices, tape_rms, tape_dir, last_sound_vol, last_sound_pitch, premat_cached_tick, premat_cache_hits, preview_cache_hits, pool_mobs, pool_ents, dropped_max_count, srv_range.0, srv_range.1, day_time, rain_level, swinging, swing_anim, p_count, s_count, fov, walk_dist, disk_fields
                )
            } else {
                let range = with_scrub_ring(|r| r.time_range()).unwrap_or((0, 0));
                format!(
                    r#"{{"enabled":{},"active":false,"min_tick":{},"max_tick":{},"playback_speed":0.00,"render_game_time":{},"texture_ticks":{},"preview_temp_chunks":{},"eye_height":{:.3},"portal_fx":{:.3},"nausea_fx":{:.3},"bolts":{},"pickups":{},"effects_count":{},"has_title":{},"audio_tape_frames":{},"audio_tape_voices":{},"audio_tape_rms":{:.4},"audio_tape_dir":{},"last_sound_vol":{:.2},"last_sound_pitch":{:.2},"premat_cached_tick":{},"premat_cache_hits":{},"preview_cache_hits":{},"pool_mobs":{},"pool_ents":{},"dropped_max_count":{},"server_min_tick":{},"server_max_tick":{},"day_time":{},"rain_level":{:.3},"swinging":{},"swing_anim":{:.2},"particles":{},"sounds":{},"fov_modifier":{:.3},"walk_dist":{:.3},{}}}"#,
                    enabled, range.0, range.1, render_gt, tex_ticks, temp_chunks, eye_h, portal_fx, nausea_fx, bolts_n, pickups_n, effects_n, has_title, tape_frames, tape_voices, tape_rms, tape_dir, last_sound_vol, last_sound_pitch, premat_cached_tick, premat_cache_hits, preview_cache_hits, pool_mobs, pool_ents, dropped_max_count, srv_range.0, srv_range.1, day_time, rain_level, swinging, swing_anim, p_count, s_count, fov, walk_dist, disk_fields
                )
            }
        }
        "seek" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            let secs: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(-1.0);
            if !is_scrubbing() {
                start_scrub(game);
            }
            step_scrub_ticks(secs * 20.0);
            snap_scrub_time_to_target();
            on_frame_render_pre(game, 0.0, 0.0);
            if let Some((curr, min_t, max_t)) = get_scrub_info() {
                format!(
                    "[RReturn] Scrubbed preview by {:.1}s to tick {:.2} ({}..{}).",
                    secs, curr, min_t, max_t
                )
            } else {
                "[RReturn] Scrub mode not active.".to_owned()
            }
        }
        "seek_ticks" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            let ticks: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(-20.0);
            if !is_scrubbing() {
                start_scrub(game);
            }
            step_scrub_ticks(ticks);
            snap_scrub_time_to_target();
            on_frame_render_pre(game, 0.0, 0.0);
            if let Some((curr, min_t, max_t)) = get_scrub_info() {
                format!(
                    "[RReturn] Scrubbed preview by {:.0} ticks to tick {:.2} ({}..{}).",
                    ticks, curr, min_t, max_t
                )
            } else {
                "[RReturn] Scrub mode not active.".to_owned()
            }
        }
        "rewind" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            let secs: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5.0);
            start_scrub(game);
            let ticks = secs * 20.0;
            step_scrub_ticks(-ticks);
            snap_scrub_time_to_target();
            on_frame_render_pre(game, 0.0, 0.0);
            commit_scrub(game);
            format!("[RReturn] Scrubbed back by {:.1} seconds.", secs)
        }
        "rewind_ticks" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            let ticks: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(20.0);
            start_scrub(game);
            step_scrub_ticks(-ticks);
            snap_scrub_time_to_target();
            on_frame_render_pre(game, 0.0, 0.0);
            commit_scrub(game);
            format!("[RReturn] Scrubbed back by {:.0} ticks.", ticks)
        }
        "policy" => {
            let psub = args.get(1).copied().unwrap_or("get");
            match psub {
                "get" => {
                    let pol = with_state(|st| st.scrub_policy.to_json());
                    serde_json::to_string_pretty(&pol).unwrap_or_else(|_| "{}".to_owned())
                }
                "set" => {
                    let key = args.get(2).copied().unwrap_or("");
                    let val = match args.get(3).copied().unwrap_or("").to_ascii_lowercase().as_str() {
                        "true" | "1" | "on" => Some(true),
                        "false" | "0" | "off" => Some(false),
                        _ => None,
                    };
                    if key.is_empty() || val.is_none() {
                        return "[RReturn] Usage: /rreturn scrub policy set <field> <true|false>".to_owned();
                    }
                    let ok = with_state_mut(|st| st.scrub_policy.set_field(key, val.unwrap()));
                    if ok {
                        save_current_settings(game);
                        format!("[RReturn] Scrub policy '{}' set to {}.", key, val.unwrap())
                    } else {
                        format!("[RReturn] Unknown scrub policy field '{}'.", key)
                    }
                }
                "reset" => {
                    with_state_mut(|st| st.scrub_policy = RollbackPolicy::default());
                    save_current_settings(game);
                    "[RReturn] Scrub policy reset to deterministic defaults.".to_owned()
                }
                _ => "[RReturn] Usage: /rreturn scrub policy <get|set|reset> [field] [value]".to_owned(),
            }
        }
        "sensitivity" | "sens" => {
            if let Some(val) = args.get(1).and_then(|s| s.parse::<i32>().ok()) {
                let clamped = val.clamp(5, 40);
                with_state_mut(|st| {
                    st.scrub_wheel_sensitivity = clamped;
                    sync_scrub_atomics_from_state(st);
                });
                save_current_settings(game);
                format!("[RReturn] Scrub wheel sensitivity set to {}.", clamped)
            } else {
                let cur = with_state(|st| st.scrub_wheel_sensitivity);
                format!("[RReturn] Scrub wheel sensitivity: {} (range: 5..40).", cur)
            }
        }
        _ => "[RReturn] Usage: /rreturn scrub [on|off|toggle|start|step <N>|commit|cancel|clear|status|rewind <sec>|sensitivity <5..40>|disk_limit <MB|default>|policy ...]".to_owned(),
    }
}

fn format_scrub_status_disk_fields(
    disk: &ScrubDiskStats,
    limit_mb: i32,
    ram_c: Option<(i64, i64)>,
    ram_s: Option<(i64, i64)>,
) -> String {
    format!(
        r#""scrub_disk_limit_mb":{},"disk_limit_bytes":{},"disk_bytes":{},"disk_raw_bytes":{},"disk_segments":{},"disk_client_segments":{},"disk_server_segments":{},"disk_min_tick":{},"disk_max_tick":{},"disk_server_min_tick":{},"disk_server_max_tick":{},"ram_min_tick":{},"ram_max_tick":{},"ram_server_min_tick":{},"ram_server_max_tick":{}"#,
        limit_mb,
        disk.limit_bytes,
        disk.used_bytes,
        disk.raw_bytes,
        disk.client_segments + disk.server_segments,
        disk.client_segments,
        disk.server_segments,
        disk.client_min_tick.unwrap_or(-1),
        disk.client_max_tick.unwrap_or(-1),
        disk.server_min_tick.unwrap_or(-1),
        disk.server_max_tick.unwrap_or(-1),
        ram_c.map(|r| r.0).unwrap_or(-1),
        ram_c.map(|r| r.1).unwrap_or(-1),
        ram_s.map(|r| r.0).unwrap_or(-1),
        ram_s.map(|r| r.1).unwrap_or(-1),
    )
}

pub fn intercept_guest_command(
    game: &mut Game<'_>,
    conn: u32,
    command: &str,
) -> ControlFlow<()> {
    let trimmed = command.trim().trim_start_matches('/');
    if trimmed.split_whitespace().next() != Some("rreturn") {
        return ControlFlow::Continue(());
    }
    let Some(host) = game.lan.as_ref() else {
        return ControlFlow::Continue(());
    };
    let requester = host.hub.guest(conn).map(|g| g.uuid);
    let is_owner = requester.is_some_and(|u| host.owner.as_ref().is_some_and(|o| o.uuid == u));
    let needs_level_4 = trimmed == "rreturn load"
        || trimmed.starts_with("rreturn load ")
        || trimmed == "rreturn rollback"
        || trimmed.starts_with("rreturn rollback ")
        || trimmed == "rreturn rewind"
        || trimmed.starts_with("rreturn rewind ")
        || trimmed == "rreturn slot load"
        || trimmed.starts_with("rreturn slot load ")
        || trimmed == "rreturn slots load"
        || trimmed.starts_with("rreturn slots load ")
        || trimmed == "rreturn slot delete"
        || trimmed.starts_with("rreturn slot delete ")
        || trimmed == "rreturn slots delete"
        || trimmed.starts_with("rreturn slots delete ")
        || trimmed.starts_with("rreturn trigger rewind")
        || trimmed == "rreturn dev"
        || trimmed.starts_with("rreturn dev ");
    let min_op = if needs_level_4 { 4 } else { 2 };
    let has_op = host.hub.guest(conn).is_some_and(|g| {
        g.permission >= min_op || host.hub.ops.get(&g.uuid).copied().unwrap_or(0) >= min_op
    });
    let is_dev_cmd = trimmed.starts_with("rreturn dev");
    let should_send = with_state(|st| st.dev_mode) || is_dev_cmd;
    let allowed = has_op || (is_owner && game.allow_commands());
    if !allowed {
        if should_send {
            if let Some(g) = host.hub.guest(conn) {
                let msg = tr("command.rreturn.no_permission");
                g.send(&C::SystemChat(play::SystemChat {
                    content: literal(&msg),
                    overlay: false,
                }));
            }
        }
        return ControlFlow::Break(());
    }
    let lines = execute_rreturn_command(game, requester, trimmed);
    if should_send {
        if let Some(host) = game.lan.as_ref()
            && let Some(g) = host.hub.guest(conn)
        {
            for line in lines {
                g.send(&C::SystemChat(play::SystemChat {
                    content: literal(&line),
                    overlay: false,
                }));
            }
        }
    }
    ControlFlow::Break(())
}