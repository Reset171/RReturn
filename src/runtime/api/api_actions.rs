use super::super::{Dim, Game};
use super::api_bridge::{
    ApiRollbackCtxGuard, ApiSaveReasonGuard, ClientPolicyHint, api_resolve_rollback_dim_with_plan_inner,
    current_client_policy_hint, publish_client_hint_from_last, push_pending_scrub_commit_overrides,
    queue_client_rollback_sync,
};
use super::api_eval::{ApiExecutionPlan, ApiExtendedPolicy};
use super::capture_timeline::create_slot_checkpoint_on_server_opts;
use super::commands_admin::delete_slot_on_server;
use super::disk_persist::{
    discard_or_wait_slot_disk_persist, dispatch_pending_disk_persists,
    enqueue_pending_disk_persist, flush_and_wait_disk_persists,
};
use super::persistence::save_slot_to_disk_with_facts;
use super::restore::rollback_slot_checkpoint_on_server_opts;
use super::scrub::{cancel_scrub, commit_scrub, start_scrub};
use super::scrub_playback::{get_scrub_info, is_scrubbing, on_frame_render_pre, session_lock};
use super::scrub_server_runtime::server_scrub_time_range;
use super::snapshots::{
    delete_client_slot_snapshot, get_client_slot_snapshot_clone, get_rollback_epoch,
    get_slot_snapshot_clone, list_memory_slots, set_client_slot_snapshot, set_slot_snapshot,
};
use super::storage::{collect_slot_ui_entries, has_disk_slot, slot_dir};
use super::types::{is_valid_slot_name, with_state, with_state_mut};
use rreturn::api as rr_api;
use std::fs;
use std::path::Path;
use std::sync::Arc;

fn copy_dir_recursive_sync(src: &Path, dst: &Path) -> std::io::Result<()> {
    if !src.exists() {
        return Ok(());
    }
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive_sync(&path, &target)?;
        } else if entry.file_type()?.is_file() {
            let _ = fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

pub fn api_copy_slot_on_server(game: &mut Game<'_>, from: &str, to: &str) -> Result<(), String> {
    let from = from.trim();
    let to = to.trim();
    if from == to {
        return Err("Source and destination slot names must differ.".to_owned());
    }
    if !is_valid_slot_name(from) || !is_valid_slot_name(to) {
        return Err("Invalid slot name: expected 1-32 [A-Za-z0-9_-].".to_owned());
    }
    flush_and_wait_disk_persists(game);
    discard_or_wait_slot_disk_persist(to);

    let ram_snap = get_slot_snapshot_clone(from);
    let src_dir = slot_dir(&game.world_root, from);
    let dst_dir = slot_dir(&game.world_root, to);
    if ram_snap.is_none() && !has_disk_slot(&game.world_root, from) {
        return Err(format!("Source slot '{}' does not exist.", from));
    }

    if let Some(snap) = ram_snap {
        set_slot_snapshot(to, Arc::clone(&snap));
        if let Some(cs) = get_client_slot_snapshot_clone(from) {
            set_client_slot_snapshot(to, Arc::new((*cs).clone()));
        } else {
            delete_client_slot_snapshot(to);
        }
        if src_dir.exists() {
            if let Some(parent) = dst_dir.parent() {
                let stage = parent.join(format!(".copy_{to}.staging"));
                let _ = fs::remove_dir_all(&stage);
                if copy_dir_recursive_sync(&src_dir, &stage).is_ok() {
                    let _ = fs::remove_dir_all(&dst_dir);
                    if fs::rename(&stage, &dst_dir).is_err() {
                        let _ = fs::remove_dir_all(&stage);
                        let _ = save_slot_to_disk_with_facts(
                            &game.world_root,
                            to,
                            &snap,
                            Some(game.res.facts()),
                        );
                    }
                }
            }
        } else {
            enqueue_pending_disk_persist(&game.world_root, to, snap);
            dispatch_pending_disk_persists(game);
        }
        return Ok(());
    }

    if let Some(parent) = dst_dir.parent() {
        let stage = parent.join(format!(".copy_{to}.staging"));
        let _ = fs::remove_dir_all(&stage);
        copy_dir_recursive_sync(&src_dir, &stage)
            .map_err(|e| format!("Failed to copy slot '{}': {e}", from))?;
        let _ = fs::remove_dir_all(&dst_dir);
        fs::rename(&stage, &dst_dir)
            .map_err(|e| format!("Failed to commit slot '{}': {e}", to))?;
    }
    Ok(())
}

pub fn api_rollback_with_options(
    game: &mut Game<'_>,
    slot: &str,
    reason: rr_api::RollbackReason,
    overrides: Option<rr_api::RollbackOverrides>,
    select_slot: bool,
    emit_log: bool,
) -> (bool, Option<i64>, String) {
    let clean = slot.trim();
    if !is_valid_slot_name(clean) {
        return (
            false,
            None,
            "Invalid slot name: expected 1-32 [A-Za-z0-9_-].".to_owned(),
        );
    }
    let silent_override = overrides.as_ref().is_some_and(|o| o.silent_chat);
    let _guard = ApiRollbackCtxGuard::push(reason, overrides);
    let ok = rollback_slot_checkpoint_on_server_opts(game, clean, emit_log && !silent_override);
    if ok {
        let target_tick = Some(game.world.game_time);
        if select_slot {
            with_state_mut(|st| st.current_slot = clean.to_owned());
        }
        (
            true,
            target_tick,
            format!("[RReturn] Rolled back to slot '{clean}'."),
        )
    } else {
        (
            false,
            None,
            format!("[RReturn] Rollback to slot '{clean}' failed or was vetoed."),
        )
    }
}

pub fn api_build_runtime_status(
    game: &Game<'_>,
    is_server: bool,
) -> rr_api::RuntimeStatusSnapshot {
    let (current_slot, has_checkpoint, scrub_enabled, last_rb_ms, last_save_ms) =
        with_state(|st| {
            (
                st.current_slot.clone(),
                st.has_checkpoint,
                st.scrub_enabled,
                st.last_benchmark.as_ref().map(|b| b.total_ms),
                st.last_save_benchmark.as_ref().map(|b| b.total_ms),
            )
        });
    let scrub_range = if is_server {
        server_scrub_time_range()
    } else {
        get_scrub_info().map(|(_, min_t, max_t)| (min_t, max_t))
    };
    let (is_scrubbing_now, scrub_cursor) = match get_scrub_info() {
        Some((cur, _, _)) => (true, Some(cur)),
        None => (is_scrubbing(), None),
    };
    let mut mem_slots = list_memory_slots();
    if mem_slots.is_empty() && has_checkpoint {
        for entry in collect_slot_ui_entries(&game.world_root, "") {
            if entry.exists && !mem_slots.contains(&entry.name) {
                mem_slots.push(entry.name);
            }
        }
    }
    mem_slots.sort();
    rr_api::RuntimeStatusSnapshot {
        world_active: true,
        game_time: game.world.game_time,
        day_time: game.world.day_time,
        active_dim: game.dim.id().to_owned(),
        current_slot,
        has_checkpoint,
        memory_slots: mem_slots,
        scrub_enabled,
        is_scrubbing: is_scrubbing_now,
        scrub_range,
        scrub_cursor,
        active_rule_count: 0,
        state_provider_count: 0,
        interceptor_count: 0,
        last_rollback_ms: last_rb_ms,
        last_save_ms,
    }
}

pub fn api_publish_runtime_status(game: &Game<'_>, is_server: bool) {
    let status = api_build_runtime_status(game, is_server);
    rr_api::update_runtime_status(status);
}

pub fn api_resolve_rollback_dim_with_plan(
    game: &Game<'_>,
    snap_active_dim_is_present: bool,
    fallback_dim: Dim,
    plan: &ApiExecutionPlan,
    dim_override: Option<Dim>,
) -> Dim {
    api_resolve_rollback_dim_with_plan_inner(
        game,
        snap_active_dim_is_present,
        fallback_dim,
        plan,
        dim_override,
    )
}

pub fn api_process_pending_server_actions(game: &mut Game<'_>) {
    if !rr_api::has_pending_server_actions() {
        return;
    }
    let actions = rr_api::take_pending_server_actions();
    for act in actions {
        match act {
            rr_api::PendingServerAction::Save {
                request_id,
                slot,
                options,
                on_done,
            } => {
                let reason = rr_api::SaveReason::Api {
                    caller_mod: options.caller_mod,
                    tag: options.tag,
                };
                let _guard = ApiSaveReasonGuard::push(reason);
                let ok = create_slot_checkpoint_on_server_opts(
                    game,
                    None,
                    &slot,
                    options.queue_disk,
                );
                if ok && options.select_slot {
                    with_state_mut(|st| st.current_slot = slot.clone());
                }
                if ok && options.queue_disk {
                    dispatch_pending_disk_persists(game);
                }
                if let Some(cb) = on_done {
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok,
                        message: if ok {
                            format!("Saved slot '{slot}'.")
                        } else {
                            format!("Failed to save slot '{slot}'.")
                        },
                        target_tick: ok.then_some(game.world.game_time),
                    });
                }
            }
            rr_api::PendingServerAction::Rollback {
                request_id,
                slot,
                options,
                on_done,
            } => {
                let reason = rr_api::RollbackReason::Api {
                    caller_mod: options.caller_mod,
                    tag: options.tag,
                };
                let epoch_before = get_rollback_epoch();
                let (ok, target_tick, message) = api_rollback_with_options(
                    game,
                    &slot,
                    reason,
                    Some(options.overrides),
                    options.select_slot,
                    true,
                );
                let epoch_after = get_rollback_epoch();
                if ok && epoch_after != epoch_before && !game.native_window() {
                    let hint: ClientPolicyHint = publish_client_hint_from_last()
                        .unwrap_or_else(|| current_client_policy_hint(game, false));
                    queue_client_rollback_sync(&slot, hint);
                }
                if let Some(cb) = on_done {
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok,
                        message,
                        target_tick,
                    });
                }
            }
            rr_api::PendingServerAction::DeleteSlot {
                request_id,
                slot,
                on_done,
            } => {
                let ok = delete_slot_on_server(game, &slot);
                if let Some(cb) = on_done {
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok,
                        message: if ok {
                            format!("Deleted slot '{slot}'.")
                        } else {
                            format!("Slot '{slot}' cannot be deleted or was not found.")
                        },
                        target_tick: None,
                    });
                }
            }
            rr_api::PendingServerAction::CopySlot {
                request_id,
                from,
                to,
                on_done,
            } => {
                let res = api_copy_slot_on_server(game, &from, &to);
                let (ok, message) = match res {
                    Ok(()) => (true, format!("Copied slot '{from}' -> '{to}'.")),
                    Err(e) => (false, e),
                };
                if let Some(cb) = on_done {
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok,
                        message,
                        target_tick: None,
                    });
                }
            }
        }
    }
    api_publish_runtime_status(game, true);
}

pub fn api_process_pending_client_actions(game: &mut Game<'_>) {
    if !rr_api::has_pending_client_actions() {
        return;
    }
    let actions = rr_api::take_pending_client_actions();
    for act in actions {
        match act {
            rr_api::PendingClientAction::ScrubStart { request_id, on_done } => {
                let enabled = with_state(|st| st.scrub_enabled);
                let ok = if enabled {
                    start_scrub(game);
                    is_scrubbing()
                } else {
                    false
                };
                if let Some(cb) = on_done {
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok,
                        message: if ok {
                            "Scrub started.".to_owned()
                        } else {
                            "Scrub could not start (disabled or vetoed).".to_owned()
                        },
                        target_tick: get_scrub_info().map(|(c, _, _)| c.round() as i64),
                    });
                }
            }
            rr_api::PendingClientAction::ScrubSeek {
                request_id,
                tick,
                on_done,
            } => {
                let mut ok = false;
                if is_scrubbing() {
                    if let Ok(mut s) = session_lock().lock() {
                        s.playback_speed = 0.0;
                        let clamped = tick.clamp(s.min_tick as f64, s.anchor_tick as f64);
                        s.target_time = clamped;
                        s.current_time = clamped;
                        ok = true;
                    }
                    if ok {
                        on_frame_render_pre(game, 0.0, 0.0);
                    }
                }
                if let Some(cb) = on_done {
                    let cur = get_scrub_info().map(|(c, _, _)| c.round() as i64);
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok,
                        message: if ok {
                            format!("Seeked scrub to tick {:.2}.", tick)
                        } else {
                            "Scrub is not active.".to_owned()
                        },
                        target_tick: cur,
                    });
                }
            }
            rr_api::PendingClientAction::ScrubCommit {
                request_id,
                overrides,
                on_done,
            } => {
                let was = is_scrubbing();
                if was {
                    push_pending_scrub_commit_overrides(overrides);
                    commit_scrub(game);
                }
                let ok = was && !is_scrubbing();
                if let Some(cb) = on_done {
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok,
                        message: if ok {
                            "Scrub committed.".to_owned()
                        } else {
                            "Scrub commit failed or was vetoed.".to_owned()
                        },
                        target_tick: Some(game.world.game_time),
                    });
                }
            }
            rr_api::PendingClientAction::ScrubCancel { request_id, on_done } => {
                let was = is_scrubbing();
                if was {
                    cancel_scrub(game);
                }
                if let Some(cb) = on_done {
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok: was,
                        message: if was {
                            "Scrub cancelled.".to_owned()
                        } else {
                            "Scrub was not active.".to_owned()
                        },
                        target_tick: Some(game.world.game_time),
                    });
                }
            }
        }
    }
}

pub fn api_resolve_effective_extended_policy(is_scrub: bool) -> ApiExtendedPolicy {
    let base = with_state(|st| if is_scrub { st.scrub_policy } else { st.policy });
    ApiExecutionPlan::build(base, is_scrub, false, None).ext_policy
}
