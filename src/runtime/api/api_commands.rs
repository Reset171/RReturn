use super::super::Game;
use super::api_bridge::{
    ApiSaveReasonGuard, api_copy_slot_on_server, api_publish_runtime_status,
    api_rollback_with_options, push_pending_scrub_commit_overrides,
};
use super::api_commands_json::{parse_rollback_overrides_json, parse_rule_spec_json};
use super::api_custom_state::api_get_scrub_custom_frame;
use super::api_eval::ApiExecutionPlan;
use super::capture_timeline::create_slot_checkpoint_on_server_opts;
use super::commands_vcs::delete_slot_on_server;
use super::disk_persist::dispatch_pending_disk_persists;
use super::policy::{has_level_4_permission, tr};
use super::scrub::{cancel_scrub, commit_scrub, start_scrub};
use super::scrub_playback::{
    get_scrub_info, is_scrubbing, on_frame_render_pre, session_lock, set_scrub_playback_speed,
};
use super::snapshots::get_slot_snapshot_clone;
use super::types::{is_valid_slot_name, with_state};
use rreturn::api as rr_api;

fn status_to_json(status: &rr_api::RuntimeStatusSnapshot, ext_policy: &BTreeMapJson) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert("world_active".to_owned(), serde_json::Value::Bool(status.world_active));
    m.insert("game_time".to_owned(), serde_json::Value::from(status.game_time));
    m.insert("day_time".to_owned(), serde_json::Value::from(status.day_time));
    m.insert("active_dim".to_owned(), serde_json::Value::String(status.active_dim.clone()));
    m.insert("current_slot".to_owned(), serde_json::Value::String(status.current_slot.clone()));
    m.insert("head_state".to_owned(), serde_json::Value::String(status.head_state.clone()));
    m.insert(
        "current_branch".to_owned(),
        status
            .current_branch
            .clone()
            .map_or(serde_json::Value::Null, serde_json::Value::String),
    );
    m.insert(
        "head_commit".to_owned(),
        status
            .head_commit
            .clone()
            .map_or(serde_json::Value::Null, serde_json::Value::String),
    );
    m.insert("has_checkpoint".to_owned(), serde_json::Value::Bool(status.has_checkpoint));
    m.insert("has_autosave".to_owned(), serde_json::Value::Bool(status.has_autosave));
    m.insert(
        "memory_slots".to_owned(),
        serde_json::Value::Array(
            status
                .memory_slots
                .iter()
                .cloned()
                .map(serde_json::Value::String)
                .collect(),
        ),
    );
    m.insert("scrub_enabled".to_owned(), serde_json::Value::Bool(status.scrub_enabled));
    m.insert("is_scrubbing".to_owned(), serde_json::Value::Bool(status.is_scrubbing));
    m.insert(
        "scrub_range".to_owned(),
        match status.scrub_range {
            Some((a, b)) => serde_json::Value::Array(vec![serde_json::Value::from(a), serde_json::Value::from(b)]),
            None => serde_json::Value::Null,
        },
    );
    m.insert(
        "scrub_cursor".to_owned(),
        status.scrub_cursor.map(serde_json::Value::from).unwrap_or(serde_json::Value::Null),
    );
    m.insert(
        "active_rule_count".to_owned(),
        serde_json::Value::from(status.active_rule_count),
    );
    m.insert(
        "state_provider_count".to_owned(),
        serde_json::Value::from(status.state_provider_count),
    );
    m.insert(
        "interceptor_count".to_owned(),
        serde_json::Value::from(status.interceptor_count),
    );
    m.insert(
        "last_rollback_ms".to_owned(),
        status.last_rollback_ms.map(serde_json::Value::from).unwrap_or(serde_json::Value::Null),
    );
    m.insert(
        "last_save_ms".to_owned(),
        status.last_save_ms.map(serde_json::Value::from).unwrap_or(serde_json::Value::Null),
    );
    m.insert("effective_policy".to_owned(), serde_json::Value::Object(ext_policy.clone()));
    serde_json::Value::Object(m)
}

type BTreeMapJson = serde_json::Map<String, serde_json::Value>;

fn policy_map_to_json(map: &std::collections::BTreeMap<String, bool>) -> serde_json::Map<String, serde_json::Value> {
    let mut m = serde_json::Map::new();
    for (k, &v) in map {
        m.insert(k.clone(), serde_json::Value::Bool(v));
    }
    m
}

fn rule_summary_to_json(r: &rr_api::RuleSummary) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert("id".to_owned(), serde_json::Value::String(r.id.clone()));
    m.insert("mod_id".to_owned(), serde_json::Value::String(r.mod_id.clone()));
    m.insert("priority".to_owned(), serde_json::Value::from(r.priority));
    m.insert("enabled".to_owned(), serde_json::Value::Bool(r.enabled));
    m.insert(
        "mode".to_owned(),
        serde_json::Value::String(match r.mode {
            rr_api::TimelineMode::Checkpoint => "checkpoint".to_owned(),
            rr_api::TimelineMode::Scrub => "scrub".to_owned(),
            rr_api::TimelineMode::Both => "both".to_owned(),
        }),
    );
    m.insert(
        "scope".to_owned(),
        serde_json::Value::String(match r.scope {
            rr_api::Scope::Process => "process".to_owned(),
            rr_api::Scope::CurrentWorld => "world".to_owned(),
        }),
    );
    m.insert("policy_count".to_owned(), serde_json::Value::from(r.policy_count));
    m.insert("block_rules".to_owned(), serde_json::Value::from(r.block_rules));
    m.insert(
        "block_entity_rules".to_owned(),
        serde_json::Value::from(r.block_entity_rules),
    );
    m.insert("entity_rules".to_owned(), serde_json::Value::from(r.entity_rules));
    m.insert("player_rules".to_owned(), serde_json::Value::from(r.player_rules));
    m.insert("attachment_rules".to_owned(), serde_json::Value::from(r.attachment_rules));
    m.insert("global_rules".to_owned(), serde_json::Value::from(r.global_rules));
    serde_json::Value::Object(m)
}

pub fn handle_api_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    let sub = args.first().copied().unwrap_or("status");
    match sub {
        "status" => {
            api_publish_runtime_status(game, true);
            let status = rr_api::runtime_status();
            let base = with_state(|st| st.policy);
            let plan = ApiExecutionPlan::build(base, false, false, None);
            let ext_json = policy_map_to_json(&plan.ext_policy.to_map());
            serde_json::to_string_pretty(&status_to_json(&status, &ext_json))
                .unwrap_or_else(|_| "{}".to_owned())
        }
        "plan" => {
            let slot = args.get(1).copied().unwrap_or("default");
            let mode_tok = args.get(2).copied().unwrap_or("checkpoint");
            let is_scrub = mode_tok.eq_ignore_ascii_case("scrub");
            let overrides = if args.len() > 3 {
                let raw = args[3..].join(" ");
                match parse_rollback_overrides_json(&raw) {
                    Ok(ov) => Some(ov),
                    Err(e) => return format!("[RReturn][API] {e}"),
                }
            } else {
                None
            };
            let prev = rr_api::preview_plan(slot, is_scrub, overrides.as_ref());
            let base = with_state(|st| if is_scrub { st.scrub_policy } else { st.policy });
            let plan = ApiExecutionPlan::build(base, is_scrub, false, overrides.as_ref());
            let mut m = serde_json::Map::new();
            m.insert("slot".to_owned(), serde_json::Value::String(prev.slot));
            m.insert("mode".to_owned(), serde_json::Value::String(prev.mode));
            m.insert(
                "active_rules".to_owned(),
                serde_json::Value::Array(
                    prev.active_rules
                        .into_iter()
                        .map(serde_json::Value::String)
                        .collect(),
                ),
            );
            m.insert("block_rule_count".to_owned(), serde_json::Value::from(prev.block_rule_count));
            m.insert(
                "block_entity_rule_count".to_owned(),
                serde_json::Value::from(prev.block_entity_rule_count),
            );
            m.insert(
                "entity_rule_count".to_owned(),
                serde_json::Value::from(prev.entity_rule_count),
            );
            m.insert(
                "player_rule_count".to_owned(),
                serde_json::Value::from(prev.player_rule_count),
            );
            m.insert(
                "attachment_rule_count".to_owned(),
                serde_json::Value::from(prev.attachment_rule_count),
            );
            m.insert(
                "global_rule_count".to_owned(),
                serde_json::Value::from(prev.global_rule_count),
            );
            m.insert("skip_client_ui".to_owned(), serde_json::Value::Bool(plan.skip_client_ui));
            m.insert("silent_chat".to_owned(), serde_json::Value::Bool(plan.silent_chat));
            m.insert(
                "effective_policy".to_owned(),
                serde_json::Value::Object(policy_map_to_json(&plan.ext_policy.to_map())),
            );
            serde_json::to_string_pretty(&serde_json::Value::Object(m))
                .unwrap_or_else(|_| "{}".to_owned())
        }
        "rules" => {
            let list: Vec<serde_json::Value> = rr_api::list_rules()
                .iter()
                .map(rule_summary_to_json)
                .collect();
            serde_json::to_string_pretty(&serde_json::Value::Array(list))
                .unwrap_or_else(|_| "[]".to_owned())
        }
        "rule" => handle_api_rule_subcommand(game, &args[1..], requester),
        "save" => {
            let slot = args.get(1).copied().unwrap_or("default");
            if !is_valid_slot_name(slot) {
                return "[RReturn][API] Invalid slot name.".to_owned();
            }
            let queue_disk = !args[2..].iter().any(|&a| a == "disk=false" || a == "nodisk");
            let select_slot = !args[2..].iter().any(|&a| a == "select=false" || a == "noselect");
            let _guard = ApiSaveReasonGuard::push(rr_api::SaveReason::Api {
                caller_mod: "cmd".to_owned(),
                tag: "command".to_owned(),
            });
            let ok = create_slot_checkpoint_on_server_opts(game, requester, slot, queue_disk);
            let _ = select_slot;
            if ok && queue_disk {
                dispatch_pending_disk_persists(game);
            }
            if ok {
                format!("[RReturn][API] Saved slot '{slot}' (disk={queue_disk}).")
            } else {
                format!("[RReturn][API] Failed to save slot '{slot}'.")
            }
        }
        "rollback" => {
            if !has_level_4_permission(game, requester) {
                return tr("command.rreturn.no_permission");
            }
            let slot = args.get(1).copied().unwrap_or("default");
            let overrides = if args.len() > 2 {
                let raw = args[2..].join(" ");
                match parse_rollback_overrides_json(&raw) {
                    Ok(ov) => Some(ov),
                    Err(e) => return format!("[RReturn][API] {e}"),
                }
            } else {
                None
            };
            let (_, _, msg) = api_rollback_with_options(
                game,
                slot,
                rr_api::RollbackReason::Api {
                    caller_mod: "cmd".to_owned(),
                    tag: "command".to_owned(),
                },
                overrides,
                true,
                true,
            );
            msg
        }
        "slot" => handle_api_slot_subcommand(game, &args[1..], requester),
        "inspect" => handle_api_inspect_subcommand(game, &args[1..]),
        _ => "[RReturn] Usage: /rreturn api <status|plan|rules|rule|save|rollback|slot|scrub|inspect> ...".to_owned(),
    }
}

fn handle_api_rule_subcommand(
    game: &Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    if !has_level_4_permission(game, requester) {
        return tr("command.rreturn.no_permission");
    }
    let sub = args.first().copied().unwrap_or("list");
    match sub {
        "list" => {
            let list: Vec<serde_json::Value> = rr_api::list_rules()
                .iter()
                .map(rule_summary_to_json)
                .collect();
            serde_json::to_string_pretty(&serde_json::Value::Array(list))
                .unwrap_or_else(|_| "[]".to_owned())
        }
        "add" => {
            let raw = args[1..].join(" ");
            if raw.trim().is_empty() {
                return "[RReturn][API] Usage: /rreturn api rule add <json>".to_owned();
            }
            match parse_rule_spec_json(&raw) {
                Ok(spec) => {
                    let h = rr_api::register_rule(spec);
                    format!("[RReturn][API] Registered rule '{}'.", h.id)
                }
                Err(e) => format!("[RReturn][API] {e}"),
            }
        }
        "remove" | "delete" => {
            let id = args.get(1).copied().unwrap_or("");
            if rr_api::unregister_rule(id) {
                format!("[RReturn][API] Removed rule '{id}'.")
            } else {
                format!("[RReturn][API] Rule '{id}' not found.")
            }
        }
        "clear" => {
            if let Some(mod_id) = args.get(1).copied() {
                let n = rr_api::unregister_mod_rules(mod_id);
                format!("[RReturn][API] Removed {n} rule(s) from '{mod_id}'.")
            } else {
                rr_api::clear_rules();
                "[RReturn][API] Cleared all API rules.".to_owned()
            }
        }
        "enable" | "disable" => {
            let enable = sub == "enable";
            let id = args.get(1).copied().unwrap_or("");
            if rr_api::set_rule_enabled(id, enable) {
                format!("[RReturn][API] Rule '{id}' enabled={enable}.")
            } else {
                format!("[RReturn][API] Rule '{id}' not found.")
            }
        }
        _ => "[RReturn][API] Usage: /rreturn api rule <list|add|remove|clear|enable|disable> ...".to_owned(),
    }
}

fn handle_api_slot_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    if !has_level_4_permission(game, requester) {
        return tr("command.rreturn.no_permission");
    }
    match args.first().copied().unwrap_or("") {
        "copy" => {
            let from = args.get(1).copied().unwrap_or("");
            let to = args.get(2).copied().unwrap_or("");
            match api_copy_slot_on_server(game, from, to) {
                Ok(()) => format!("[RReturn][API] Copied slot '{from}' -> '{to}'."),
                Err(e) => format!("[RReturn][API] {e}"),
            }
        }
        "delete" => {
            let name = args.get(1).copied().unwrap_or("");
            if delete_slot_on_server(game, name) {
                format!("[RReturn][API] Deleted slot '{name}'.")
            } else {
                format!("[RReturn][API] Failed to delete slot '{name}'.")
            }
        }
        _ => "[RReturn][API] Usage: /rreturn api slot <copy <from> <to>|delete <name>>".to_owned(),
    }
}

fn handle_api_inspect_subcommand(game: &Game<'_>, args: &[&str]) -> String {
    match args.first().copied().unwrap_or("custom_states") {
        "custom_states" => {
            let slot = args.get(1).copied().unwrap_or("HEAD");
            let cid = rr_vcs::resolve_commit_id(&game.world_root, slot)
                .unwrap_or_else(|_| slot.to_owned());
            let mut m = serde_json::Map::new();
            if let Some(snap) = get_slot_snapshot_clone(&cid) {
                if let Some(cs) = &snap.custom_states {
                    for (k, v) in cs.iter() {
                        m.insert(k.clone(), serde_json::Value::from(v.len()));
                    }
                }
            }
            if let Some((cur, _, _)) = get_scrub_info()
                && let Some(sc) = api_get_scrub_custom_frame(cur.round() as i64)
            {
                let mut sm = serde_json::Map::new();
                for (k, v) in sc.iter() {
                    sm.insert(k.clone(), serde_json::Value::from(v.len()));
                }
                m.insert("scrub_active_frame".to_owned(), serde_json::Value::Object(sm));
            }
            serde_json::to_string_pretty(&serde_json::Value::Object(m))
                .unwrap_or_else(|_| "{}".to_owned())
        }
        _ => "[RReturn][API] Usage: /rreturn api inspect custom_states [slot]".to_owned(),
    }
}

pub fn handle_api_client_subcommand(game: &mut Game<'_>, args: &[&str]) -> String {
    if !has_level_4_permission(game, None) {
        return tr("command.rreturn.no_permission");
    }
    let sub = args.first().copied().unwrap_or("status");
    match sub {
        "status" => {
            api_publish_runtime_status(game, false);
            let status = rr_api::runtime_status();
            let base = with_state(|st| st.scrub_policy);
            let plan = ApiExecutionPlan::build(base, true, false, None);
            serde_json::to_string_pretty(&status_to_json(
                &status,
                &policy_map_to_json(&plan.ext_policy.to_map()),
            ))
            .unwrap_or_else(|_| "{}".to_owned())
        }
        "start" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            start_scrub(game);
            if is_scrubbing() {
                "[RReturn][API] Scrub started.".to_owned()
            } else {
                "[RReturn][API] Scrub start failed or was vetoed.".to_owned()
            }
        }
        "seek" => {
            if !is_scrubbing() {
                return "[RReturn][API] Scrub mode not active.".to_owned();
            }
            let Some(target) = args.get(1).and_then(|s| s.parse::<f64>().ok()) else {
                return "[RReturn][API] Usage: /rreturn api scrub seek <tick>".to_owned();
            };
            if let Ok(mut s) = session_lock().lock() {
                s.playback_speed = 0.0;
                let clamped = target.clamp(s.min_tick as f64, s.anchor_tick as f64);
                s.target_time = clamped;
                s.current_time = clamped;
            }
            on_frame_render_pre(game, 0.0, 0.0);
            if let Some((cur, min_t, max_t)) = get_scrub_info() {
                format!("[RReturn][API] Scrub cursor at {cur:.2} ({min_t}..{max_t}).")
            } else {
                "[RReturn][API] Scrub mode not active.".to_owned()
            }
        }
        "play" => {
            if !is_scrubbing() {
                start_scrub(game);
            }
            let speed = args.get(1).and_then(|s| s.parse::<f64>().ok()).unwrap_or(-1.0);
            set_scrub_playback_speed(speed);
            format!("[RReturn][API] Scrub speed set to {speed:.2}x.")
        }
        "pause" => {
            set_scrub_playback_speed(0.0);
            "[RReturn][API] Scrub paused.".to_owned()
        }
        "commit" => {
            if !is_scrubbing() {
                return "[RReturn][API] Scrub mode not active.".to_owned();
            }
            let overrides = if args.len() > 1 {
                let raw = args[1..].join(" ");
                match parse_rollback_overrides_json(&raw) {
                    Ok(ov) => Some(ov),
                    Err(e) => return format!("[RReturn][API] {e}"),
                }
            } else {
                None
            };
            push_pending_scrub_commit_overrides(overrides);
            commit_scrub(game);
            if is_scrubbing() {
                "[RReturn][API] Scrub commit was vetoed.".to_owned()
            } else {
                "[RReturn][API] Scrub committed.".to_owned()
            }
        }
        "cancel" => {
            cancel_scrub(game);
            "[RReturn][API] Scrub cancelled.".to_owned()
        }
        _ => "[RReturn][API] Usage: /rreturn api scrub <status|start|seek|play|pause|commit|cancel> ...".to_owned(),
    }
}
