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
        "tnt_window" | "tnt_rng_window" => handle_tnt_window_subcommand(game, &words[2..]),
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
                Some("slots" | "slot") => {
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
        _ => "[RReturn] Usage: /rreturn <set|load|json|status|slot|policy|metrics|anchor|death|autosave|tnt_window|scrub|api|settings|bench|f3|dev>".to_owned(),
    };
    vec![reply]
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
        "api" if matches!(it.next(), Some("save")) => {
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
        "api" if matches!(it.next(), Some("rollback" | "load")) => {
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
            Some("slots" | "slot") => {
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

    let is_rollback = trimmed == "rreturn load"
        || trimmed.starts_with("rreturn load ")
        || trimmed == "rreturn rollback"
        || trimmed.starts_with("rreturn rollback ")
        || trimmed == "rreturn rewind"
        || trimmed.starts_with("rreturn rewind ")
        || trimmed.starts_with("rreturn slot load ")
        || trimmed.starts_with("rreturn trigger rewind")
        || trimmed == "rreturn api rollback"
        || trimmed.starts_with("rreturn api rollback ");
    let ui_save = command_save_slot(trimmed).map(|s| (s.to_owned(), capture_client_ui_snapshot(game)));
    let is_bench_telemetry = is_bench_telemetry_command(trimmed);
    let is_telemetry_output = is_telemetry_output_command(trimmed);
    let needs_level_4 = is_rollback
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
                    let hint = current_client_policy_hint(game, false);
                    apply_client_rollback_with_ui_preopened(
                        game,
                        &actual_slot,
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
            let hint = current_client_policy_hint(game, false);
            apply_client_rollback_with_ui_opts(
                game,
                &slot,
                !hint.skip_client_ui,
                !hint.silent_chat,
            );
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