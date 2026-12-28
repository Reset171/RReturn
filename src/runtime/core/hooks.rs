use super::super::{
    native_lifecycle::WorldPhase,
    Game, LanHost,
};
use super::adaptive::tick_autosave_on_server;
use super::capture::create_checkpoint_on_server;
use super::capture_timeline::create_commit_on_server_opts;
use super::det_rng::*;
use super::disk_persist::*;
use super::disk_schema_entities::DiskUiSnapshot;
use super::hydration::hydrate_commit_from_disk_on_server;
use super::load_disk::load_commit_from_disk;
use super::restore::{rollback_checkpoint_on_server, rollback_slot_checkpoint_on_server};
use super::restore_client::{
    apply_client_level_rollback, apply_client_rollback_with_ui,
    apply_client_rollback_with_ui_preopened,
};
use super::scrub::{cancel_scrub, ensure_scrub_pointer_free};
use super::scrub_disk_store::{
    scrub_disk_close_world, scrub_disk_flush_sync, scrub_disk_is_open, scrub_disk_open_world,
};
use super::scrub_server::{clear_server_scrub, flush_server_scrub_to_disk, init_server_scrub_from_disk};
use super::scrub_hud::{
    activate_scrub_virtual_cursor_for_render, consume_scrub_hud_release, draw_scrub_hud,
    draw_virtual_cursor, get_scrub_real_cursor, handle_scrub_hud_mouse_pressed,
    handle_scrub_hud_mouse_released, restore_scrub_real_cursor,
};
use super::settings_ui::{
    close_global_settings_modal, flush_settings_ui_actions, handle_screen_char_typed,
    is_global_modal_open, is_settings_ui_open, request_open_settings_ui, reset_settings_ui_state,
    sync_settings_player_heads,
};
use super::settings_ui_draw::set_player_head_skins;
use super::snapshots::*;
use super::types::*;
use super::ui::{load_saved_settings, save_current_settings};
use super::ui_snapshot::*;
use std::cell::RefCell;
use std::ops::ControlFlow;

use super::hooks_hotkeys::{
    clear_async_hotkey_state, poll_async_hotkey_events,
    sync_client_after_server_rollback_if_needed,
};
use super::hooks_input::flush_pending_screen_hotkey;
use super::status_hud::{
    status_hud_begin, status_hud_finish, status_hud_finish_or_record, StatusOpKind,
};

pub fn handle_server_started(game: &mut Game<'_>) {
    clear_async_hotkey_state();
    reset_det_rng_for_world(game.level.seed);
    close_global_settings_modal();
    set_active_ui_world_root(&game.world_root);
    load_saved_settings(game);
    clear_all_slots();
    clear_pending_disk_persists();
    clear_session_entity_ids();
    observe_session_entity_ids(game);
    clear_client_snapshots();
    clear_chat_journal();
    set_player_head_skins(Default::default());
    with_scrub_ring_mut(|r| r.clear());
    clear_server_scrub();
    reset_client_load_settle();
    reset_server_load_settle();
    clear_reverse_audio_cache();
    let scrub_en = with_state(|st| st.scrub_enabled);
    let scrub_disk_en = with_state(|st| st.scrub_disk_enabled);
    game.audio.record_heard = scrub_en;
    if scrub_en {
        if game.audio.capture.is_none() {
            game.audio.capture = Some(Vec::new());
        }
        if scrub_disk_en {
            let (srv_seed, srv_time) = if let Some(ref srv) = game.integrated {
                srv.call(|s| (s.level.seed, s.world.game_time))
                    .unwrap_or((game.level.seed, game.world.game_time))
            } else {
                (game.level.seed, game.world.game_time)
            };
            scrub_disk_open_world(&game.world_root, srv_seed, srv_time);
            with_scrub_ring_mut(|r| {
                r.sync_disk_client_world(game);
            });
            if let Some(ref srv) = game.integrated {
                srv.call(|s| {
                    init_server_scrub_from_disk(s);
                });
            } else {
                init_server_scrub_from_disk(game);
            }
        } else {
            scrub_disk_close_world();
        }
    } else {
        game.audio.capture = None;
        scrub_disk_close_world();
    }
    let persisted_head = rr_vcs::read_head(&game.world_root);
    let head_cid = rr_vcs::resolve_head_commit(&game.world_root);
    let has_autosave = rr_vcs::resolve_commit_id(&game.world_root, rr_vcs::AUTOSAVE_BRANCH).is_ok();
    let mut restored_anchors = HashSet::new();
    let mut restored_save_tick = game.world.game_time;
    if let Some(ref cid) = head_cid {
        if let Some(snap) = load_commit_from_disk(&game.world_root, cid) {
            restored_anchors = snap.anchor_ids.clone();
            restored_save_tick = snap.game_time;
            set_commit_snapshot(cid, Arc::new(snap));
        }
    }
    let players = collect_online_players(game);
    with_state_mut(|st| {
        st.sync_head(persisted_head, head_cid);
        st.has_autosave = has_autosave;
        st.online_players = players;
        st.anchor_ids = restored_anchors;
        st.pending_death_rollback = None;
        st.last_save_tick = restored_save_tick;
        st.current_interval_ticks = i64::from(st.fixed_interval_sec.max(5)) * 20;
        st.last_rollback_tick = None;
        st.last_boss_death_tick = -9999;
        st.current_intensity = 0.0;
        st.peak_intensity = 0.0;
        st.relax_ticks = 0;
    });
}

pub fn handle_lifecycle(game: &mut Game<'_>, phase: WorldPhase) {
    match phase {
        WorldPhase::WorldCloseFinal
        | WorldPhase::WorldCloseFailed
        | WorldPhase::WorldOpenFailed => {
            if matches!(phase, WorldPhase::WorldCloseFinal) {
                if with_state(|st| st.scrub_enabled) && scrub_disk_is_open() {
                    with_scrub_ring_mut(|r| r.flush_client_to_disk(game));
                }
                if let Some(ref srv) = game.integrated {
                    let _ = srv.call(|s| flush_and_wait_disk_persists(s));
                } else {
                    flush_and_wait_disk_persists(game);
                }
            }
            clear_async_hotkey_state();
            flush_background_disk_worker_only();
            clear_pending_disk_persists();
            scrub_disk_close_world();
            mark_det_rng_server_thread(false);
            clear_active_ui_world_root();
            reset_settings_ui_state();
            set_player_head_skins(Default::default());
            clear_chat_journal();
            clear_all_slots();
            clear_spawn_tracker_history();
            clear_session_entity_ids();
            clear_client_snapshots();
            with_scrub_ring_mut(|r| r.clear());
            clear_server_scrub();
            reset_client_load_settle();
            reset_server_load_settle();
            clear_reverse_audio_cache();
            api_clear_scrub_custom();
            rr_api::prune_world_scoped();
            game.audio.capture = None;
            game.audio.record_heard = false;
            with_state_mut(|st| {
                st.pending_death_rollback = None;
            });
        }
        _ => {}
    }
}

pub fn handle_tick(game: &mut Game<'_>) {
    poll_async_hotkey_events(game);
    api_process_pending_client_actions(game);
    if let Some((sync_slot, hint)) = take_pending_client_rollback_sync() {
        let t_sync = std::time::Instant::now();
        close_client_container_local(game);
        game.screen = super::super::Screen::Playing;
        apply_client_rollback_with_ui_opts(
            game,
            &sync_slot,
            !hint.skip_client_ui,
            !hint.silent_chat,
        );
        status_hud_finish_or_record(
            StatusOpKind::Rollback,
            true,
            t_sync.elapsed().as_secs_f64() * 1000.0,
        );
    }
    update_client_load_settle(game);
    tick_ui_mode_guard();
    flush_pending_screen_hotkey(game);
    flush_settings_ui_actions(game);
    sync_chat_journal(game);
    let scrub_en = with_state(|st| st.scrub_enabled);
    if scrub_en {
        if game.audio.capture.is_none() {
            game.audio.capture = Some(Vec::new());
        }
        if !game.audio.record_heard {
            game.audio.record_heard = true;
        }
    } else {
        if game.audio.capture.is_some() {
            game.audio.capture = None;
        }
        if game.audio.record_heard {
            game.audio.record_heard = false;
        }
    }

    if scrub_en
        && !is_scrubbing()
        && game.native_window()
        && is_scrub_recordable_client(game)
    {
        tick_post_commit_mob_continuity();
        with_scrub_ring_mut(|r| {
            r.record_tick(game);
        });
    } else if !is_scrubbing() {
        tick_post_commit_mob_continuity();
    }

    if game.screen == super::super::Screen::Dead {
        let should_rollback_cfg = with_state(|st| st.death_rollback && st.has_checkpoint);
        let mut death_decision_ok = true;
        let mut death_slot_override: Option<String> = None;
        let mut death_overrides: Option<rr_api::RollbackOverrides> = None;
        let mut death_victim_uuid: Option<u128> = None;
        if should_rollback_cfg {
            let (v_uuid, v_name) = find_local_player_identity(game).unwrap_or((0, String::new()));
            death_victim_uuid = (v_uuid != 0).then_some(v_uuid);
            let active_slot = with_state(|st| st.current_slot.clone());
            match api_intercept_death_once(
                v_uuid,
                &v_name,
                true,
                &active_slot,
                game.world.game_time,
            ) {
                DeathInterceptOutcome::Cancel => {
                    death_decision_ok = false;
                }
                DeathInterceptOutcome::Proceed {
                    slot_override,
                    overrides,
                } => {
                    death_slot_override = slot_override;
                    death_overrides = overrides;
                }
            }
        }
        if should_rollback_cfg && death_decision_ok {
            status_hud_begin(StatusOpKind::DeathRollback);
            game.screen = super::super::Screen::Playing;
            game.ui.death_time = 0;
            game.ui.died_at = None;
            game.ui.death_confirm = None;
            game.boss_overlay.reset();
            if let Some(p) = game.player.as_mut() {
                let _ = p.set_health(20.0, false);
                p.health.dead = false;
                p.invulnerable = false;
                p.may_fly = false;
                p.spectator = false;
                p.flying = false;
                p.fall_distance = 0.0;
                p.health.hurt.no_action_time = 0;
                p.health.hurt.cooldown = 0;
                p.health.hurt.last_hurt = 0.0;
                p.health.hurt.hurt_duration = 0;
                p.health.hurt.hurt_time = 0;
                p.health.hurt.last_source = None;
                p.health.hurt.last_stamp = 0;
                p.health.hurt_animation_time = 0;
                p.health.hurt_dir = 0.0;
                p.health.indicated_dir = None;
            }
            if let Some(server) = &game.integrated {
                let ui_world_root = resolve_ui_world_root(&game.world_root);
                let expected_cid = death_slot_override
                    .as_deref()
                    .and_then(|spec| rr_vcs::resolve_commit_id(&ui_world_root, spec).ok())
                    .or_else(|| with_state(|st| st.head_commit.clone()));
                let preloaded_ui = expected_cid.as_deref().and_then(get_cached_client_ui_slot);
                let local_policy = resolve_local_client_policy(game, false);
                let mut actual_slot = expected_cid.clone().unwrap_or_default();
                let res = server
                    .call(move |srv| {
                        let _rb_guard = ApiRollbackCtxGuard::push(
                            rr_api::RollbackReason::DeathRollback {
                                victim_uuid: death_victim_uuid,
                            },
                            death_overrides,
                        );
                        let resolved_ov = death_slot_override
                            .as_deref()
                            .and_then(|spec| rr_vcs::resolve_commit_id(&srv.world_root, spec).ok());
                        let ok = if let Some(ref ov_slot) = death_slot_override {
                            rollback_slot_checkpoint_on_server(srv, ov_slot)
                        } else if with_state(|st| st.head_commit.is_some()) {
                            rollback_checkpoint_on_server(srv)
                        } else {
                            rollback_slot_checkpoint_on_server(srv, rr_vcs::AUTOSAVE_BRANCH)
                        };
                        if !ok {
                            return None;
                        }
                        let s = resolved_ov
                            .or_else(|| with_state(|st| st.head_commit.clone()))
                            .or_else(|| {
                                rr_vcs::resolve_commit_id(&srv.world_root, rr_vcs::AUTOSAVE_BRANCH)
                                    .ok()
                            })
                            .unwrap_or_default();
                        let matched_ui =
                            preloaded_ui.filter(|_| Some(s.as_str()) == expected_cid.as_deref());
                        let pre = preopen_client_ui_on_server(srv, &s, matched_ui, &local_policy);
                        Some((s, pre))
                    })
                    .flatten();
                let preopened = res.map(|(s, pre)| {
                    actual_slot = s;
                    pre
                });
                let ok = preopened.is_some();
                let hint = current_client_policy_hint(game, false);
                apply_client_rollback_with_ui_preopened(
                    game,
                    &actual_slot,
                    !hint.skip_client_ui,
                    !hint.silent_chat,
                    preopened,
                );
                status_hud_finish(ok);
            } else {
                let _rb_guard = ApiRollbackCtxGuard::push(
                    rr_api::RollbackReason::DeathRollback {
                        victim_uuid: death_victim_uuid,
                    },
                    death_overrides,
                );
                let ok = if let Some(ref ov_slot) = death_slot_override {
                    rollback_slot_checkpoint_on_server(game, ov_slot)
                } else {
                    rollback_checkpoint_on_server(game)
                };
                let cid = with_state(|st| st.head_commit.clone()).unwrap_or_default();
                let hint = current_client_policy_hint(game, false);
                apply_client_rollback_with_ui_opts(
                    game,
                    &cid,
                    !hint.skip_client_ui,
                    !hint.silent_chat,
                );
                status_hud_finish(ok);
            }
            return;
        }
    }

    poll_async_hotkey_events(game);
    sync_client_after_server_rollback_if_needed(game);
}

pub fn handle_server_tick_start(game: &mut Game<'_>) {
    dispatch_pending_disk_persists(game);
    if game.clock.runs_normally() {
        record_spawn_tracker_step(game);
    }
}

pub fn handle_server_tick(game: &mut Game<'_>, world_running: bool) {
    mark_det_rng_server_thread(true);
    observe_session_entity_ids(game);
    update_server_load_settle(game);
    if game.world.game_time % 20 == 0 || with_state(|st| st.online_players.is_empty()) {
        let players = collect_online_players(game);
        if !players.is_empty() {
            with_state_mut(|st| {
                if st.online_players != players {
                    st.online_players = players;
                }
            });
        }
    }
    if with_state(|st| st.scrub_enabled) && !is_scrubbing() && world_running {
        record_server_tick(game);
    }

    let (do_save, do_load, dead_rollback) = with_state_mut(|st| {
        (
            std::mem::replace(&mut st.pending_save_request, false),
            std::mem::replace(&mut st.pending_load_request, false),
            st.pending_death_rollback.take(),
        )
    });

    if do_save {
        let _save_guard = ApiSaveReasonGuard::push(rr_api::SaveReason::Hotkey);
        let ok = create_checkpoint_on_server(game, None);
        if !game.serving() {
            status_hud_finish(ok);
        }
    }
    if do_load || dead_rollback.is_some() {
        let _async_guard = game.serving().then(ServerAsyncRollbackGuard::enter);
        let (ok, slot) = if let Some(victim_uuid) = dead_rollback {
            let death_ctx = take_pending_death_ctx();
            let (slot_ov, ov) = match death_ctx {
                Some((s, o)) => (s, o),
                None => (None, None),
            };
            let target_slot = slot_ov.unwrap_or_else(|| {
                with_state(|st| {
                    st.head_commit
                        .clone()
                        .unwrap_or_else(|| rr_vcs::AUTOSAVE_BRANCH.to_owned())
                })
            });
            let (ok, _, _) = api_rollback_with_options(
                game,
                &target_slot,
                rr_api::RollbackReason::DeathRollback {
                    victim_uuid: Some(victim_uuid),
                },
                ov,
                false,
                true,
            );
            (
                ok,
                with_state(|st| st.head_commit.clone()).unwrap_or(target_slot),
            )
        } else {
            let _rb_guard =
                ApiRollbackCtxGuard::push(rr_api::RollbackReason::HotkeyLoad, None);
            let ok = rollback_checkpoint_on_server(game);
            (ok, with_state(|st| st.head_commit.clone()).unwrap_or_default())
        };
        let hint = current_client_policy_hint(game, false);
        if !game.serving() {
            apply_client_rollback_with_ui_opts(
                game,
                &slot,
                !hint.skip_client_ui,
                !hint.silent_chat,
            );
            status_hud_finish(ok);
        } else if ok {
            publish_async_server_rollback_for_owner(
                game,
                get_rollback_epoch(),
                slot,
                hint.skip_client_ui,
            );
        } else {
            status_hud_finish(false);
        }
        api_publish_runtime_status(game, true);
        return;
    }

    api_process_pending_server_actions(game);

    if !world_running {
        dispatch_pending_disk_persists(game);
        return;
    }

    if let Some(head_cid) = with_state(|st| st.head_commit.clone()) {
        if !game.world.chunks.is_empty() {
            let needs_hydration = get_commit_snapshot_clone(&head_cid)
                .is_none_or(|s| !s.levels.contains_key(&game.dim));
            if needs_hydration {
                let _ = hydrate_commit_from_disk_on_server(game, &head_cid);
            }
        }
        if let Ok(mut tr) = loop_tracker().write() {
            tr.record_tick(game.world.game_time, &game.mobs);
        }
    }

    tick_autosave_on_server(game);
    dispatch_pending_disk_persists(game);
    if game.world.game_time % 5 == 0 {
        api_publish_runtime_status(game, true);
    }
}

pub fn intercept_guest_die(
    game: &mut Game<'_>,
    gi: usize,
    _conn: u32,
) -> ControlFlow<()> {
    let now = game.world.game_time;
    let Some(host) = game.lan.as_mut() else {
        return ControlFlow::Continue(());
    };
    if gi >= host.hub.guests.len() || host.hub.guests[gi].health > 0.0 || host.hub.guests[gi].dead {
        return ControlFlow::Continue(());
    }
    let player_uuid = host.hub.guests[gi].uuid;
    let victim_name = host.hub.guests[gi].name.clone();
    let online: Vec<u128> = host
        .hub
        .guests
        .iter()
        .filter(|g| g.placed)
        .map(|g| g.uuid)
        .collect();

    let pre_check = with_state(|st| {
        if !st.death_rollback || (!st.has_checkpoint && !st.has_autosave) {
            return None;
        }
        let active_anchors = resolve_anchors(&st.anchor, &online, now, None);
        let is_anchor =
            active_anchors.contains(&player_uuid) || st.anchor_ids.contains(&player_uuid);
        if !is_anchor {
            return None;
        }
        let cd = st.anchor.rollback_cooldown_seconds;
        if cd > 0
            && let Some(last) = st.last_rollback_tick
            && now >= last
            && now - last < i64::from(cd) * 20
        {
            return None;
        }
        Some((is_anchor, st.current_slot.clone()))
    });
    let Some((is_anchor, active_slot)) = pre_check else {
        return ControlFlow::Continue(());
    };
    let (slot_override, overrides) =
        match api_intercept_death_once(player_uuid, &victim_name, is_anchor, &active_slot, now) {
            DeathInterceptOutcome::Cancel => return ControlFlow::Continue(()),
            DeathInterceptOutcome::Proceed {
                slot_override,
                overrides,
            } => (slot_override, overrides),
        };
    store_pending_death_ctx(slot_override, overrides);

    let should_intercept = with_state_mut(|st| {
        if !st.death_rollback || (!st.has_checkpoint && !st.has_autosave) {
            return false;
        }
        st.last_rollback_tick = Some(now);
        st.pending_death_rollback = Some(player_uuid);
        true
    });

    if !should_intercept {
        return ControlFlow::Continue(());
    }
    status_hud_begin(StatusOpKind::DeathRollback);

    let Some(host) = game.lan.as_mut() else {
        return ControlFlow::Continue(());
    };
    if gi >= host.hub.guests.len() {
        return ControlFlow::Continue(());
    }
    host.hub.guests.update(gi, |g| {
        g.health = 20.0;
        g.dead = false;
        g.death_time = 0;
        g.sent_health = None;
        if let Some(m) = g.motion.as_mut() {
            m.health.dead = false;
            m.invulnerable = false;
            m.may_fly = false;
            m.spectator = false;
            m.flying = false;
            m.fall_distance = 0.0;
            m.health.hurt.no_action_time = 0;
            m.health.hurt.cooldown = 0;
            m.health.hurt.last_hurt = 0.0;
            m.health.hurt.hurt_duration = 0;
            m.health.hurt.hurt_time = 0;
            m.health.hurt.last_source = None;
            m.health.hurt.last_stamp = 0;
            m.health.hurt_animation_time = 0;
            m.health.hurt_dir = 0.0;
            m.health.indicated_dir = None;
            let _ = m.set_health(20.0, false);
        }
    });
    ControlFlow::Break(())
}


pub fn on_world_saved_flush_scrub(game: &mut Game<'_>) {
    bump_world_disk_mutation_epoch();
    if !with_state(|st| st.scrub_enabled) || !scrub_disk_is_open() {
        return;
    }
    if game.integrated.is_none() {
        flush_server_scrub_to_disk(game);
        scrub_disk_flush_sync();
    } else {
        with_scrub_ring_mut(|r| r.flush_client_to_disk(game));
        if let Some(ref srv) = game.integrated {
            srv.call(|s| flush_server_scrub_to_disk(s));
        }
        scrub_disk_flush_sync();
    }
}

pub fn on_server_stopping_flush_scrub(game: &mut Game<'_>) {
    flush_and_wait_disk_persists(game);
    if !with_state(|st| st.scrub_enabled) || !scrub_disk_is_open() {
        return;
    }
    if game.integrated.is_none() {
        flush_server_scrub_to_disk(game);
        scrub_disk_flush_sync();
    }
}

pub fn on_client_world_closing_flush_scrub(game: &mut Game<'_>) {
    if with_state(|st| st.scrub_enabled) {
        if is_scrubbing() {
            cancel_scrub(game);
        }
        if scrub_disk_is_open() {
            with_scrub_ring_mut(|r| r.flush_client_to_disk(game));
            if let Some(ref srv) = game.integrated {
                let _ = srv.call(|s| flush_server_scrub_to_disk(s));
            }
            scrub_disk_flush_sync();
        }
    }
    with_scrub_ring_mut(|r| r.clear());
    if let Some(ref srv) = game.integrated {
        let _ = srv.call(|_| clear_server_scrub());
    } else {
        clear_server_scrub();
    }
    clear_reverse_audio_cache();
    game.audio.capture = None;
    game.audio.record_heard = false;
    scrub_disk_close_world();
}

pub fn on_client_stopping_flush_scrub(game: &mut Game<'_>) {
    if !with_state(|st| st.scrub_enabled) {
        scrub_disk_close_world();
        return;
    }
    if is_scrubbing() {
        cancel_scrub(game);
    }
    if scrub_disk_is_open() {
        with_scrub_ring_mut(|r| r.flush_client_to_disk(game));
        if let Some(ref srv) = game.integrated {
            srv.call(|s| flush_server_scrub_to_disk(s));
        }
    }
    scrub_disk_close_world();
}

