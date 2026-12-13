use super::super::{Dim, Game};
use super::api_bridge::{
    ApiRollbackCtxGuard, ApiSaveReasonGuard, ClientPolicyHint, api_resolve_rollback_dim_with_plan_inner,
    current_client_policy_hint, publish_client_hint_from_last, push_pending_scrub_commit_overrides,
    queue_client_rollback_sync,
};
use super::api_eval::{ApiExecutionPlan, ApiExtendedPolicy};
use super::capture_timeline::{
    create_commit_on_server_opts, create_slot_checkpoint_on_server_opts,
};
use super::commands_vcs::{delete_slot_on_server, sync_head_state_from_disk};
use super::disk_persist::{
    discard_or_wait_slot_disk_persist, dispatch_pending_disk_persists,
    flush_and_wait_disk_persists,
};
use super::restore::{
    checkout_and_rollback_on_server, rollback_checkpoint_on_server_opts,
    rollback_slot_checkpoint_on_server_opts,
};
use super::scrub::{cancel_scrub, commit_scrub, start_scrub};
use super::scrub_playback::{get_scrub_info, is_scrubbing, on_frame_render_pre, session_lock};
use super::scrub_server_runtime::server_scrub_time_range;
use super::snapshots::{
    get_rollback_epoch, get_slot_snapshot_clone, list_memory_slots,
};
use super::storage::collect_slot_ui_entries;
use super::types::{with_state, with_state_mut};
use rreturn::api as rr_api;
use std::sync::Arc;

pub fn api_copy_slot_on_server(game: &mut Game<'_>, from: &str, to: &str) -> Result<(), String> {
    let from = from.trim();
    let to = to.trim();
    if from == to {
        return Err("Source and destination branch names must differ.".to_owned());
    }
    if !rr_vcs::is_valid_branch_name(from) || !rr_vcs::is_valid_branch_name(to) {
        return Err("Invalid branch name: expected 1-32 [A-Za-z0-9_-].".to_owned());
    }
    flush_and_wait_disk_persists(game);
    discard_or_wait_slot_disk_persist(to);
    if rr_vcs::branch_exists(&game.world_root, to) {
        rr_vcs::delete_branch(&game.world_root, to)?;
    }
    rr_vcs::create_branch(&game.world_root, to, Some(from), false, true)?;
    let head = rr_vcs::read_head(&game.world_root);
    let head_cid = rr_vcs::resolve_head_commit(&game.world_root);
    let has_auto = rr_vcs::resolve_commit_id(&game.world_root, rr_vcs::AUTOSAVE_BRANCH).is_ok();
    with_state_mut(|st| {
        st.sync_head(head, head_cid);
        st.has_autosave = has_auto;
    });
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
    let is_head_alias = clean.is_empty() || clean == "default" || clean == "HEAD";
    if !is_head_alias
        && !rr_vcs::is_valid_branch_name(clean)
        && rr_vcs::resolve_commit_id(&game.world_root, clean).is_err()
    {
        return (
            false,
            None,
            "Invalid branch or revision name.".to_owned(),
        );
    }
    let silent_override = overrides.as_ref().is_some_and(|o| o.silent_chat);
    let _guard = ApiRollbackCtxGuard::push(reason, overrides);
    let ok = if is_head_alias {
        rollback_checkpoint_on_server_opts(game, emit_log && !silent_override)
    } else if select_slot {
        checkout_and_rollback_on_server(game, clean, None, emit_log && !silent_override).is_ok()
    } else {
        rollback_slot_checkpoint_on_server_opts(game, clean, emit_log && !silent_override)
    };
    if ok {
        let target_tick = Some(game.world.game_time);
        (
            true,
            target_tick,
            format!("[RReturn] Rolled back to '{clean}'."),
        )
    } else {
        (
            false,
            None,
            format!("[RReturn] Rollback to '{clean}' failed or was vetoed."),
        )
    }
}

pub fn api_build_runtime_status(
    game: &Game<'_>,
    is_server: bool,
) -> rr_api::RuntimeStatusSnapshot {
    let (
        current_slot,
        head_state_enum,
        head_commit,
        has_checkpoint,
        has_autosave,
        scrub_enabled,
        last_rb_ms,
        last_save_ms,
    ) = with_state(|st| {
        (
            st.active_ref_label(),
            st.head_state.clone(),
            st.head_commit.clone(),
            st.has_checkpoint,
            st.has_autosave,
            st.scrub_enabled,
            st.last_benchmark.as_ref().map(|b| b.total_ms),
            st.last_save_benchmark.as_ref().map(|b| b.total_ms),
        )
    });
    let head_state = match &head_state_enum {
        rr_vcs::HeadState::Branch { .. } => "branch".to_owned(),
        rr_vcs::HeadState::Detached { .. } => "detached".to_owned(),
        rr_vcs::HeadState::None => "none".to_owned(),
    };
    let current_branch = head_state_enum.branch_name().map(str::to_owned);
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
        head_state,
        current_branch,
        head_commit,
        has_checkpoint,
        has_autosave,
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
                let target_cid = with_state(|st| st.head_commit.clone()).unwrap_or_default();
                let mut ok = create_slot_checkpoint_on_server_opts(
                    game,
                    None,
                    &slot,
                    options.queue_disk,
                );
                let _ = target_cid;
                if ok && !options.select_slot {
                    // API Save with select_slot=false оставляет текущий HEAD нетронутым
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
                let target_cid = with_state(|st| st.head_commit.clone()).unwrap_or_else(|| slot.clone());
                if ok && epoch_after != epoch_before && !game.native_window() {
                    let hint: ClientPolicyHint = publish_client_hint_from_last()
                        .unwrap_or_else(|| current_client_policy_hint(game, false));
                    queue_client_rollback_sync(&target_cid, hint);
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
            rr_api::PendingServerAction::Commit {
                request_id,
                branch,
                message,
                queue_disk,
                on_done,
            } => {
                let _guard = ApiSaveReasonGuard::push(rr_api::SaveReason::Api {
                    caller_mod: "api".to_owned(),
                    tag: "commit".to_owned(),
                });
                let cid = create_commit_on_server_opts(
                    game,
                    None,
                    branch.as_deref(),
                    rr_vcs::CommitKind::Api,
                    &message,
                    queue_disk,
                    None,
                );
                let ok = cid.is_some();
                if ok && queue_disk {
                    dispatch_pending_disk_persists(game);
                }
                if let Some(cb) = on_done {
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok,
                        message: cid
                            .as_deref()
                            .map(|c| format!("Committed #{}.", rr_vcs::short_commit_id(c)))
                            .unwrap_or_else(|| "Failed to create commit.".to_owned()),
                        target_tick: ok.then_some(game.world.game_time),
                    });
                }
            }
            rr_api::PendingServerAction::SwitchBranch {
                request_id,
                branch,
                create,
                on_done,
            } => {
                let (ok, message, target_tick) = if create {
                    match rr_vcs::create_branch(&game.world_root, &branch, None, true, false) {
                        Ok(_) => {
                            sync_head_state_from_disk(&game.world_root);
                            (true, format!("Switched to new branch '{branch}'."), Some(game.world.game_time))
                        }
                        Err(e) => (false, e, None),
                    }
                } else {
                    let epoch_before = get_rollback_epoch();
                    match checkout_and_rollback_on_server(game, &branch, Some(&branch), true) {
                        Ok((_, cid)) => {
                            if get_rollback_epoch() != epoch_before && !game.native_window() {
                                let hint: ClientPolicyHint = publish_client_hint_from_last()
                                    .unwrap_or_else(|| current_client_policy_hint(game, false));
                                queue_client_rollback_sync(&cid, hint);
                            }
                            (
                                true,
                                format!("Switched to branch '{branch}' (#{}).", rr_vcs::short_commit_id(&cid)),
                                Some(game.world.game_time),
                            )
                        }
                        Err(e) => (false, e, None),
                    }
                };
                if let Some(cb) = on_done {
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok,
                        message,
                        target_tick,
                    });
                }
            }
            rr_api::PendingServerAction::CheckoutRevision {
                request_id,
                revision,
                on_done,
            } => {
                let epoch_before = get_rollback_epoch();
                let (ok, message, target_tick) =
                    match checkout_and_rollback_on_server(game, &revision, None, true) {
                        Ok((_, cid)) => {
                            if get_rollback_epoch() != epoch_before && !game.native_window() {
                                let hint: ClientPolicyHint = publish_client_hint_from_last()
                                    .unwrap_or_else(|| current_client_policy_hint(game, false));
                                queue_client_rollback_sync(&cid, hint);
                            }
                            (
                                true,
                                format!("Checked out #{}.", rr_vcs::short_commit_id(&cid)),
                                Some(game.world.game_time),
                            )
                        }
                        Err(e) => (false, e, None),
                    };
                if let Some(cb) = on_done {
                    cb(rr_api::ActionOutcome {
                        request_id,
                        ok,
                        message,
                        target_tick,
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
