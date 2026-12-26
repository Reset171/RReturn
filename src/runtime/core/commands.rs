use super::super::{Game, LanHost};
use super::capture::*;
use super::capture_timeline::create_commit_on_server_opts;
use super::commands_vcs::*;
use super::disk_persist::*;
use super::disk_schema_entities::DiskUiSnapshot;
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
use super::status_hud::{clear_status_hud, status_hud_begin, status_hud_finish, StatusOpKind};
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
        "json" => {
            if words.get(2).copied() == Some("mobs") {
                report_zone_mobs_json(game, &words[3..])
            } else {
                report_status_json(game)
            }
        }
        "status" => {
            if words.get(2).copied() == Some("--json") {
                report_status_json(game)
            } else {
                report_status(game)
            }
        }
        "commit" => {
            let msg = if words.len() > 2 && words[2] == "-m" {
                words[3..].join(" ")
            } else {
                words[2..].join(" ")
            };
            let _guard = ApiSaveReasonGuard::push(rr_api::SaveReason::Command);
            if let Some(cid) = create_commit_on_server_opts(
                game,
                requester,
                None,
                rr_vcs::CommitKind::Manual,
                &msg,
                true,
                None,
            ) {
                let lbl = with_state(|st| st.active_ref_label());
                format!(
                    "[RReturn] Committed #{} on '{}'.",
                    rr_vcs::short_commit_id(&cid),
                    lbl
                )
            } else {
                tr("command.rreturn.set.failed")
            }
        }
        "branch" | "branches" => handle_branch_subcommand(game, &words[2..], requester),
        "switch" => handle_switch_subcommand(game, &words[2..], requester),
        "checkout" => handle_checkout_subcommand(game, &words[2..], requester),
        "reset" => handle_reset_subcommand(game, &words[2..], requester),
        "log" => handle_log_subcommand(game, &words[2..]),
        "commit-delete" | "delete_commit" => {
            handle_commit_delete_subcommand(game, &words[2..], requester)
        }
        "gc" => handle_gc_subcommand(game, requester),
        "set" | "save" => {
            if words.len() <= 2 || words[2] == "default" {
                if create_checkpoint_on_server(game, requester) {
                    tr("command.rreturn.set.success")
                } else {
                    tr("command.rreturn.set.failed")
                }
            } else if words[2] == "-m" {
                let msg = words[3..].join(" ");
                let _guard = ApiSaveReasonGuard::push(rr_api::SaveReason::Command);
                if let Some(cid) = create_commit_on_server_opts(
                    game,
                    requester,
                    None,
                    rr_vcs::CommitKind::Manual,
                    &msg,
                    true,
                    None,
                ) {
                    format!("[RReturn] Committed #{}.", rr_vcs::short_commit_id(&cid))
                } else {
                    tr("command.rreturn.set.failed")
                }
            } else {
                let branch = words[2];
                if !rr_vcs::is_valid_branch_name(branch) {
                    "[RReturn] Invalid branch name: use 1-32 characters of [A-Za-z0-9_-]."
                        .to_owned()
                } else if create_slot_checkpoint_on_server(game, requester, branch) {
                    tr_args("command.rreturn.set.slot_success", &[branch])
                } else {
                    tr_args("command.rreturn.set.slot_failed", &[branch])
                }
            }
        }
        "load" | "rollback" => {
            if !has_level_4_permission(game, requester) {
                tr("command.rreturn.no_permission")
            } else if words.len() <= 2 || words[2] == "default" || words[2] == "HEAD" {
                if rollback_checkpoint_on_server(game) {
                    tr_args(
                        "command.rreturn.load.success",
                        &[&game.world.game_time.to_string()],
                    )
                } else {
                    tr("command.rreturn.load.failed")
                }
            } else {
                let rev = words[2];
                if checkout_and_rollback_on_server(game, rev, None, true).is_ok() {
                    let lbl = with_state(|st| st.active_ref_label());
                    tr_args(
                        "command.rreturn.load.slot_success",
                        &[&lbl, &game.world.game_time.to_string()],
                    )
                } else {
                    tr_args("command.rreturn.load.slot_failed", &[rev])
                }
            }
        }
        "slot" | "slots" => handle_slot_subcommand(game, &words[2..], requester),
        "policy" => handle_policy_subcommand(game, &words[2..]),
        "metrics" => report_metrics_json(game),
        "rewind" => {
            if !has_level_4_permission(game, requester) {
                tr("command.rreturn.no_permission")
            } else if words.len() <= 2 || words[2] == "default" || words[2] == "HEAD" {
                if rollback_checkpoint_on_server(game) {
                    format!(
                        "[RReturn] Immediate rewind executed at tick {}.",
                        game.world.game_time
                    )
                } else {
                    "[RReturn] Rewind failed: no commit found.".to_owned()
                }
            } else {
                let rev = words[2];
                if checkout_and_rollback_on_server(game, rev, None, true).is_ok() {
                    format!("[RReturn] Immediate rewind executed to '{}'.", rev)
                } else {
                    format!("[RReturn] Rewind failed: '{}' not found.", rev)
                }
            }
        }
        "trigger" => handle_trigger_subcommand(game, &words[2..], requester),
        "scrub" => handle_scrub_subcommand(game, &words[2..], requester),
        "api" => handle_api_subcommand(game, &words[2..], requester),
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
            clear_prewarmed_fast_chunks();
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
        "tnt_impulse" | "tnt_det" => handle_tnt_impulse_subcommand(game, &words[2..]),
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
        "status_hud" | "badge" => {
            let mode = words.get(2).copied().unwrap_or("status");
            let next = match mode {
                "on" | "enable" | "true" | "1" => Some(true),
                "off" | "disable" | "false" | "0" => Some(false),
                "toggle" => Some(with_state(|st| !st.status_hud)),
                _ => None,
            };
            let val = if let Some(v) = next {
                with_state_mut(|st| {
                    st.status_hud = v;
                    sync_scrub_atomics_from_state(st);
                });
                if !v {
                    clear_status_hud();
                }
                save_current_settings(game);
                v
            } else {
                with_state(|st| st.status_hud)
            };
            format!(
                "[RReturn] Operation Status Badge: {}.",
                if val { "ON" } else { "OFF" }
            )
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
                Some("branches" | "branch" | "slots" | "slot") => {
                    request_open_settings_tab(game, Some(UiTab::Slots));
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
        _ => "[RReturn] Usage: /rreturn <commit|branch|switch|checkout|log|reset|gc|set|load|json|status|policy|metrics|anchor|death|autosave|tnt_impulse|scrub|api|settings|bench|f3|dev>".to_owned(),
    };
    vec![reply]
}

fn is_command_save_ui(trimmed: &str) -> bool {
    let mut it = trimmed.split_whitespace();
    if it.next() != Some("rreturn") {
        return false;
    }
    match it.next() {
        Some("set" | "save" | "commit") => true,
        Some("slot" | "slots") => it.next() == Some("save"),
        Some("trigger") => matches!(it.next(), Some("checkpoint" | "save")),
        Some("api") => it.next() == Some("save"),
        _ => false,
    }
}

fn is_command_rollback(trimmed: &str) -> bool {
    let mut it = trimmed.split_whitespace();
    if it.next() != Some("rreturn") {
        return false;
    }
    match it.next() {
        Some("load" | "rollback" | "rewind" | "checkout" | "reset") => true,
        Some("switch") => !matches!(it.next(), Some("-c" | "--create") | None),
        Some("slot" | "slots") => it.next() == Some("load"),
        Some("trigger") => it.next() == Some("rewind"),
        Some("api") => matches!(it.next(), Some("rollback" | "load")),
        _ => false,
    }
}

fn command_load_slot(trimmed: &str) -> Option<&str> {
    let mut it = trimmed.split_whitespace();
    if it.next()? != "rreturn" {
        return None;
    }
    match it.next()? {
        "load" | "rollback" | "rewind" | "checkout" | "reset" | "switch" => {
            let arg = it.next().unwrap_or("HEAD");
            (!arg.is_empty() && !arg.starts_with('-')).then_some(arg)
        }
        "slot" | "slots" if it.next() == Some("load") => {
            it.next().or(Some("HEAD"))
        }
        "trigger" if it.next() == Some("rewind") => {
            it.next().or(Some("HEAD"))
        }
        "api" if matches!(it.next(), Some("rollback" | "load")) => {
            it.next().or(Some("HEAD"))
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
            Some("branches" | "branch" | "slots" | "slot") => {
                request_open_settings_tab(game, Some(UiTab::Slots));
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

    if trimmed == "rreturn api scrub" || trimmed.starts_with("rreturn api scrub ") {
        let words: Vec<&str> = trimmed.split_whitespace().collect();
        let line = handle_api_client_subcommand(game, &words[3..]);
        if is_telemetry_output_command(trimmed) {
            mark_telemetry_chat_text(&line);
        }
        mod_chat(game, &line);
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

    let is_rollback = is_command_rollback(trimmed);
    let ui_save = is_command_save_ui(trimmed).then(|| capture_client_ui_snapshot(game));
    let is_bench_telemetry = is_bench_telemetry_command(trimmed);
    let is_telemetry_output = is_telemetry_output_command(trimmed);
    let needs_level_4 = is_rollback
        || trimmed.starts_with("rreturn branch delete ")
        || trimmed.starts_with("rreturn branch rm ")
        || trimmed.starts_with("rreturn commit-delete ")
        || trimmed.starts_with("rreturn delete_commit ")
        || trimmed == "rreturn gc"
        || trimmed.starts_with("rreturn gc ")
        || trimmed == "rreturn slot delete"
        || trimmed.starts_with("rreturn slot delete ")
        || trimmed == "rreturn slots delete"
        || trimmed.starts_with("rreturn slots delete ")
        || trimmed == "rreturn api rule"
        || trimmed.starts_with("rreturn api rule ")
        || trimmed == "rreturn api slot"
        || trimmed.starts_with("rreturn api slot ")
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
        let rev_hint = command_load_slot(trimmed).unwrap_or("HEAD");
        let ui_world_root = resolve_ui_world_root(&game.world_root);
        let expected_cid = rr_vcs::resolve_commit_id(&ui_world_root, rev_hint)
            .ok()
            .or_else(|| with_state(|st| st.head_commit.clone()));
        let preloaded_ui = expected_cid.as_deref().and_then(get_cached_client_ui_slot);
        let local_policy = resolve_local_client_policy(game, false);
        Some((expected_cid, preloaded_ui, local_policy))
    } else {
        None
    };
    if is_rollback {
        status_hud_begin(StatusOpKind::Rollback);
    } else if ui_save.is_some() {
        status_hud_begin(StatusOpKind::Save);
    }
    if let Some(server) = &game.integrated {
        let t_ipc = std::time::Instant::now();
        let ui_disk_opt = ui_save.as_ref().map(DiskUiSnapshot::from_live);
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
                    None,
                    String::new(),
                    None,
                    None,
                );
            }
            let epoch_before = get_rollback_epoch();
            with_state_mut(|st| st.last_created_commit_id = None);
            let lines = execute_rreturn_command(srv, None, &cmd_owned);
            let created_cid = with_state_mut(|st| st.last_created_commit_id.take());
            let head_now = with_state(|st| st.head_state.clone());
            let cid_now = with_state(|st| st.head_commit.clone()).unwrap_or_default();
            if let Some(ui_disk) = ui_disk_opt
                && let Some(ref saved_cid) = created_cid
                && !lines.iter().any(|l| {
                    l.contains("Failed")
                        || l.contains("Не удалось")
                        || l.contains("Invalid")
                        || l.contains("permission")
                        || l.contains("прав")
                })
            {
                let path = rr_vcs::commit_dir(&root, saved_cid).join("ui.rrsn");
                enqueue_ui_disk_persist(path, ui_disk);
            }
            let did_rollback = is_rollback && get_rollback_epoch() != epoch_before;
            if let Some((expected_cid, preloaded_ui, local_policy)) = rollback_plan
                && did_rollback
            {
                let matched_ui = preloaded_ui
                    .filter(|_| expected_cid.as_deref() == Some(cid_now.as_str()));
                let preopened =
                    preopen_client_ui_on_server(srv, &cid_now, matched_ui, &local_policy);
                (
                    true,
                    root,
                    lines,
                    true,
                    Some(head_now),
                    cid_now,
                    created_cid,
                    Some(preopened),
                )
            } else {
                (
                    true,
                    root,
                    lines,
                    false,
                    Some(head_now),
                    cid_now,
                    created_cid,
                    None,
                )
            }
        });
        let ipc_call_ns = t_ipc.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        let is_save_op = ui_save.is_some();
        if let Some((
            allowed,
            srv_root,
            lines,
            did_rollback,
            head_now,
            actual_cid,
            created_cid,
            preopened,
        )) = call_res
        {
            set_active_ui_world_root(&srv_root);
            let mut save_ok = false;
            if allowed {
                if let Some(h) = head_now {
                    with_state_mut(|st| {
                        st.sync_head(
                            h,
                            (!actual_cid.is_empty()).then(|| actual_cid.clone()),
                        )
                    });
                }
                if let Some(ui_snap) = ui_save
                    && let Some(ref saved_cid) = created_cid
                    && !lines.iter().any(|l| {
                        l.contains("Failed")
                            || l.contains("Не удалось")
                            || l.contains("Invalid")
                            || l.contains("permission")
                            || l.contains("прав")
                    })
                {
                    if let Some(cur) = pre_cursor {
                        record_client_commit_cursor(saved_cid, game.dim, cur);
                    }
                    let t_ui = std::time::Instant::now();
                    cache_client_ui_slot(saved_cid, std::sync::Arc::new(ui_snap));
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
                    save_ok = true;
                }
                if did_rollback {
                    let t_cli = std::time::Instant::now();
                    close_client_container_local(game);
                    game.screen = super::super::Screen::Playing;
                    let hint = current_client_policy_hint(game, false);
                    apply_client_rollback_with_ui_preopened(
                        game,
                        &actual_cid,
                        !hint.skip_client_ui,
                        !hint.silent_chat,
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
            if is_rollback {
                status_hud_finish(allowed && did_rollback);
            } else if is_save_op {
                status_hud_finish(save_ok);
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
        } else if is_rollback || is_save_op {
            status_hud_finish(false);
        }
    } else {
        let is_save_op = ui_save.is_some();
        let permitted = if needs_level_4 {
            has_level_4_permission(game, None)
        } else {
            has_cheat_permission(game, None)
        };
        if !permitted {
            if is_rollback || is_save_op {
                status_hud_finish(false);
            }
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
        let epoch_before = get_rollback_epoch();
        with_state_mut(|st| st.last_created_commit_id = None);
        let lines = execute_rreturn_command(game, None, &cmd_owned);
        let created_cid = with_state_mut(|st| st.last_created_commit_id.take());
        let mut save_ok = false;
        if let Some(ui_snap) = ui_save
            && let Some(ref cid) = created_cid
            && !lines.iter().any(|l| {
                l.contains("Failed")
                    || l.contains("Не удалось")
                    || l.contains("Invalid")
                    || l.contains("permission")
                    || l.contains("прав")
            })
        {
            let root = resolve_ui_world_root(&game.world_root);
            save_client_ui_slot(&root, cid, ui_snap);
            save_ok = true;
        }
        if is_rollback {
            let did_rb = get_rollback_epoch() != epoch_before;
            if did_rb {
                let cid = with_state(|st| st.head_commit.clone()).unwrap_or_default();
                let hint = current_client_policy_hint(game, false);
                apply_client_rollback_with_ui_opts(
                    game,
                    &cid,
                    !hint.skip_client_ui,
                    !hint.silent_chat,
                );
            }
            status_hud_finish(did_rb);
        } else if is_save_op {
            status_hud_finish(save_ok);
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
        || trimmed == "rreturn api"
        || trimmed.starts_with("rreturn api ")
        || matches!(
            trimmed,
            "rreturn slots"
                | "rreturn slot"
                | "rreturn slots list"
                | "rreturn slot list"
                | "rreturn branch"
                | "rreturn branches"
                | "rreturn branch list"
                | "rreturn branches list"
                | "rreturn log"
                | "rreturn gc"
        )
        || trimmed.starts_with("rreturn log ")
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
    let _async_guard =
        (game.serving() && is_command_rollback(trimmed)).then(ServerAsyncRollbackGuard::enter);
    let epoch_before = get_rollback_epoch();
    let lines = execute_rreturn_command(game, owner, trimmed);
    let epoch_after = get_rollback_epoch();
    if epoch_after != epoch_before && game.serving() {
        let cid = with_state(|st| st.head_commit.clone().unwrap_or_else(|| st.active_ref_label()));
        publish_async_server_rollback_for_owner(game, epoch_after, cid, false);
    }
    drop(_async_guard);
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

pub fn intercept_guest_command(
    game: &mut Game<'_>,
    conn: u32,
    command: &str,
) -> ControlFlow<bool> {
    let trimmed = command.trim().trim_start_matches('/');
    if trimmed.split_whitespace().next() != Some("rreturn") {
        return ControlFlow::Continue(());
    }
    let Some(host) = game.lan.as_ref() else {
        return ControlFlow::Continue(());
    };
    let requester = host.hub.guest(conn).map(|g| g.uuid);
    let is_owner = requester.is_some_and(|u| host.owner.as_ref().is_some_and(|o| o.uuid == u));
    let needs_level_4 = is_command_rollback(trimmed)
        || trimmed.starts_with("rreturn branch delete ")
        || trimmed.starts_with("rreturn branch rm ")
        || trimmed.starts_with("rreturn commit-delete ")
        || trimmed.starts_with("rreturn delete_commit ")
        || trimmed == "rreturn gc"
        || trimmed.starts_with("rreturn gc ")
        || trimmed == "rreturn slot delete"
        || trimmed.starts_with("rreturn slot delete ")
        || trimmed == "rreturn slots delete"
        || trimmed.starts_with("rreturn slots delete ")
        || trimmed == "rreturn api rollback"
        || trimmed.starts_with("rreturn api rollback ")
        || trimmed == "rreturn api rule"
        || trimmed.starts_with("rreturn api rule ")
        || trimmed == "rreturn api slot"
        || trimmed.starts_with("rreturn api slot ")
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
        return ControlFlow::Break(false);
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
    ControlFlow::Break(true)
}