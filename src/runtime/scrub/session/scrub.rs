use super::super::{
    Dim, ExperienceOrb, FallingBlock, Game, ItemEntity, Mob,
    commands::OtherEntity,
    dragon::Crystal,
    game_mode::mode_from_id,
};
use super::policy::RollbackPolicy;
use super::restore::apply_timeline_snapshot_on_server;
use super::restore_client::apply_client_level_rollback;
use super::scrub_audio::{reset_scrub_audio_tape, stream_scrub_audio_frame};
use super::scrub_continuity::capture_client_continuity_tick;
use super::scrub_disk_store::{scrub_disk_prefetch_client, scrub_disk_truncate_after};
use super::scrub_hud::*;
use super::scrub_interpolate::{
    apply_block_rewind_to_game, apply_interpolated_poses_to_game, clear_preview_temp_chunks,
    reset_scrub_preview_cache_hits, reset_scrub_ui_preview_cache,
};
use super::scrub_perf::*;
use super::scrub_server::{
    cancel_pre_materialize_target, materialize_server_scrub, pre_materialize_server_scrub,
    release_pre_materialize_in_flight, request_pre_materialize_target, server_scrub_time_range,
    truncate_server_scrub_after,
};
use super::scrub_timeline::{with_scrub_ring, with_scrub_ring_mut};
use super::scrub_visual_fx::{
    capture_client_visual_fx, restore_client_visual_fx_exact, ClientVisualFxSnapshot,
};
use super::snapshots::{BreathSnapshot, DragonSnapshot, RocketSnapshot, TridentSnapshot};
use super::types::*;
use super::ui_snapshot::*;
use horizon_client::{
    block_entity_anim::BlockEntityAnims,
    boss_overlay::BossOverlay,
    chunk::Chunk,
    containers::BlockEntity,
    entities::{ArmorStand, Cushion, Experience, ItemFrame, Painting},
    fast_hash::FxHashMap,
    items::ItemStack,
    lan::abilities::PlayerAbilities,
    world::Weather,
    worldborder::WorldBorder,
};
use horizon_gameplay::{
    boats::Boat,
    minecarts::Minecart,
    tnt::PrimedTnt,
};
use horizon_protocol::packets::play::{self, Clientbound as C};
use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;


use super::scrub_anchor::*;
use super::scrub_playback::*;

pub fn next_remote_fence_nonce() -> u64 {
    static FENCE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    FENCE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub fn send_owner_remote_fence(srv: &Game<'_>, nonce: u64) -> bool {
    let Some(host) = srv.lan.as_ref() else {
        return false;
    };
    let owner_uuid = host.owner.as_ref().map(|o| o.uuid);
    let pkt = C::CustomPayload(horizon_protocol::packets::custom_payload::CustomPayload {
        channel: "rreturn:fence".to_owned(),
        data: nonce.to_le_bytes().to_vec(),
    });
    let Ok(body) = pkt.try_encode() else {
        return false;
    };
    for g in host.hub.guests.as_slice() {
        if g.address == horizon_client::lan::conn::MEMORY_ADDRESS
            && owner_uuid.is_none_or(|u| g.uuid == u)
            && g.participates_online()
        {
            g.sender.send(body.clone());
            g.sender.flush();
            return true;
        }
    }
    false
}

pub fn start_scrub(game: &mut Game<'_>) {
    if game.rreturn_is_world_loading()
        || is_client_post_load_settling(game)
        || is_scrub_initial_sync_pending(game)
    {
        return;
    }
    if !with_state(|st| st.scrub_enabled) {
        mod_chat(game, &tr("command.rreturn.scrub.disabled"));
        return;
    }
    if !has_level_4_permission(game, None) {
        mod_chat(game, &tr("command.rreturn.no_permission"));
        return;
    }
    if game.remote.is_some() && game.integrated.is_none() {
        mod_chat(game, &tr("command.rreturn.no_permission"));
        return;
    }
    if session_lock().lock().is_ok_and(|s| s.active) {
        return;
    }

    let start_fence = next_remote_fence_nonce();
    let (srv_frozen, srv_now_tick, server_range, players, fenced) =
        if let Some(server) = &game.integrated {
            server
                .call(move |srv| {
                    let prev = srv.clock.frozen();
                    srv.clock.set_frozen(true);
                    if let Some(host) = srv.lan.as_ref() {
                        let pkt = C::TickingState(play::TickingState {
                            rate: srv.clock.rate(),
                            frozen: true,
                        });
                        host.hub.broadcast_level(&pkt);
                    }
                    let fenced = send_owner_remote_fence(srv, start_fence);
                    (
                        prev,
                        Some(srv.world.game_time),
                        server_scrub_time_range(),
                        collect_online_players(srv),
                        fenced,
                    )
                })
                .unwrap_or((game.clock.frozen(), None, None, Vec::new(), false))
        } else {
            (
                game.clock.frozen(),
                None,
                server_scrub_time_range(),
                Vec::new(),
                false,
            )
        };
    if !players.is_empty() {
        with_state_mut(|st| st.online_players = players);
    }

    if game.remote.is_some() {
        game.rreturn_drain_remote_until_fence(fenced.then_some(start_fence), false);
    }

    with_scrub_ring_mut(|r| {
        r.sync_disk_client_world(game);
        r.poll_startup_disk_pools(game, true);
        r.hydrate_pending_particles_if_needed(game);
        r.flush_pending_deltas_for_scrub_start(game);
        if let Some(last) = r.disk_client_segs.last() {
            scrub_disk_prefetch_client(&[last.seg_id]);
        }
    });

    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if s.active {
        return;
    }

    let client_now_tick = game.world.game_time;
    let client_range = with_scrub_ring(|r| r.time_range());

    let (min_tick, max_tick, client_max_tick) = match (client_range, server_range) {
        (Some((cmin, cmax)), Some((smin, smax))) => (cmin.max(smin), smax, Some(cmax)),
        (Some((cmin, cmax)), None) => (cmin, cmax, Some(cmax)),
        (None, Some((_smin, smax))) => (smax, smax, None),
        (None, None) => {
            let t = srv_now_tick.unwrap_or(client_now_tick);
            (t, t, None)
        }
    };

    let min_tick_raw = min_tick.min(max_tick);
    if api_before_scrub_start(
        srv_now_tick.unwrap_or(client_now_tick).max(max_tick),
        min_tick_raw,
        max_tick,
        game.dim.id(),
    )
    .is_err()
    {
        if let Some(server) = &game.integrated {
            let _ = server.call(move |srv| {
                srv.clock.set_frozen(srv_frozen);
                if let Some(host) = srv.lan.as_ref() {
                    let pkt = C::TickingState(play::TickingState {
                        rate: srv.clock.rate(),
                        frozen: srv_frozen,
                    });
                    host.hub.broadcast_level(&pkt);
                }
            });
        }
        return;
    }

    s.active = true;
    s.anchor_tick = match srv_now_tick {
        Some(srv_t) => srv_t.max(max_tick),
        None => client_now_tick.max(max_tick),
    };
    s.min_tick = min_tick.min(s.anchor_tick);
    s.current_time = s.anchor_tick as f64;
    s.target_time = s.current_time;
    s.prev_applied_time = s.current_time;
    s.playback_speed = 0.0;
    s.last_frame_time = Some(Instant::now());
    s.last_scroll_time = None;
    s.scroll_velocity = 0.0;
    s.jog_accel = 1.0;
    s.start_time = Some(Instant::now());
    s.applied_block_tick = client_max_tick.unwrap_or(s.anchor_tick).max(s.anchor_tick);
    s.was_frozen_before_scrub = game.clock.frozen();
    s.server_was_frozen_before_scrub = srv_frozen;
    let anchor_tick_for_ring = s.anchor_tick;
    let start_t = s.current_time;
    SCRUB_ACTIVE.store(true, std::sync::atomic::Ordering::Release);
    drop(s);

    let anchor_snapshot = capture_anchor_client_state(game);
    let sync_anchor_cont = with_scrub_ring_mut(|r| {
        r.pending_disk_dim_snapshots.remove(&anchor_snapshot.dim);
        r.dim_snapshots
            .insert(anchor_snapshot.dim, anchor_snapshot.chunks.clone());
        r.pools_dirty = true;
        r.dim_visuals
            .insert(anchor_snapshot.dim, anchor_snapshot.dim_visual.clone());
        r.dim_snapshot_ticks
            .insert(anchor_snapshot.dim, anchor_tick_for_ring);
        r.frames
            .back()
            .is_some_and(|f| f.game_time == anchor_tick_for_ring)
    });
    if sync_anchor_cont {
        capture_client_continuity_tick(game, anchor_tick_for_ring);
    }
    ANCHOR_STATE.with(|cell| {
        *cell.borrow_mut() = Some(anchor_snapshot);
    });
    reset_scrub_ui_preview_cache();
    reset_scrub_preview_cache_hits();
    reset_scrub_hud_state();
    reset_scrub_audio_tape(Some(game), true);
    cancel_pre_materialize_target();
    LAST_PREMAT_SENT.with(|cell| *cell.borrow_mut() = (i64::MIN, None));
    LAST_LAN_ENV_SENT.with(|cell| *cell.borrow_mut() = (i64::MIN, None));
    game.reset_inventory_clicks();

    game.stop_mining();
    if let Some(c) = game.audio.capture.as_mut() {
        c.clear();
    }
    game.clock.set_frozen(true);

    if let Some(r) = game.remote.as_mut() {
        r.stepped.clear();
        r.lerps.clear();
        r.cart_lerps.clear();
        r.head_lerps.clear();
    }

    apply_interpolated_poses_to_game(game, start_t);
    rrtl_prefetch_latest_client_segments(3);
    ensure_scrub_pointer_free(game);
}

fn clear_sprint_on_commit(game: &mut Game<'_>) {
    let keep_sprint = game.rreturn_sprint_held();
    if let Some(p) = game.player.as_mut() {
        if !keep_sprint {
            p.sprint_input = Default::default();
            let _ = p.set_sprinting(false);
        }
        if let Ok(spd) = p.attribute("minecraft:movement_speed") {
            p.speed = spd as f32;
        }
    }
    let target_fov = game.rreturn_compute_target_fov_modifier();
    game.view.fov_modifier = target_fov;
    game.view.old_fov_modifier = target_fov;
}

pub fn commit_scrub(game: &mut Game<'_>) {
    restore_scrub_real_cursor(game);
    let saved_real_cursor = game.cursor();
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }

    let final_tick = s.current_time.round() as i64;
    let anchor = s.anchor_tick;
    let final_time = s.current_time;
    let was_frozen = s.was_frozen_before_scrub;
    let srv_was_frozen = s.server_was_frozen_before_scrub;
    s.active = false;
    s.start_time = None;
    s.playback_speed = 0.0;
    s.last_frame_time = None;
    s.scroll_velocity = 0.0;
    s.jog_accel = 1.0;
    s.applied_block_tick = final_tick;
    drop(s);

    game.extras.frame_partial_ticks = None;
    let saved_anchor = ANCHOR_STATE.with(|cell| cell.borrow_mut().take());
    let anchor_dim = saved_anchor.as_ref().map(|a| a.dim);
    let anchor_clocks = saved_anchor
        .as_ref()
        .map(|a| (a.texture_ticks, a.visual_offset));
    clear_preview_temp_chunks(game);
    reset_scrub_ui_preview_cache();
    reset_scrub_hud_state();
    reset_scrub_audio_tape(Some(game), false);
    LAST_PREMAT_SENT.with(|cell| *cell.borrow_mut() = (i64::MIN, None));

    if final_tick < anchor {
        let (target_ui, target_visual_fx, target_flash, target_vignette): (
            Option<ClientUiSnapshot>,
            Option<ClientVisualFxSnapshot>,
            Option<u32>,
            Option<f32>,
        ) = with_scrub_ring(|r| {
            r.find_frame_clone(final_tick)
                .map(|f| {
                    (
                        Some((*f.rare.ui).clone()),
                        Some((*f.rare.visual_fx).clone()),
                        Some(f.rare.flash),
                        Some(f.vignette_brightness),
                    )
                })
                .unwrap_or((None, None, None, None))
        });
        let t_commit_start = std::time::Instant::now();
        apply_interpolated_poses_to_game(game, final_time);
        set_scrub_virtual_cursor(None);
        game.extras.frame_partial_ticks = None;
        let preview_pose_us = t_commit_start.elapsed().as_micros() as u64;

        let pre_fence = next_remote_fence_nonce();
        let post_fence = next_remote_fence_nonce();
        let pending_api_ov = take_pending_scrub_commit_overrides();
        let t_srv_call = std::time::Instant::now();
        let (did_rollback, restored_frozen, pre_fenced, post_fenced, mat_us, srb_us) = if let Some(server) = &game.integrated {
            server
                .call(move |srv| {
                    let t_mat_0 = std::time::Instant::now();
                    if let Some((snap, touched_unloaded, future_region_files)) =
                        materialize_server_scrub(srv, final_tick)
                    {
                        let mat_us = t_mat_0.elapsed().as_micros() as u64;
                        let pre_fenced = send_owner_remote_fence(srv, pre_fence);
                        let t_srb_0 = std::time::Instant::now();
                        let _rb_guard = ApiRollbackCtxGuard::push(
                            rr_api::RollbackReason::ScrubCommit {
                                target_tick: final_tick,
                            },
                            pending_api_ov,
                        );
                        let ok = apply_timeline_snapshot_on_server(
                            srv,
                            &snap,
                            RollbackOrigin::ScrubSnapshot {
                                target_tick: final_tick,
                                touched_unloaded,
                                future_region_files,
                            },
                        );
                        let srb_us = t_srb_0.elapsed().as_micros() as u64;
                        if ok {
                            truncate_server_scrub_after(snap.game_time);
                        }
                        let frozen = srv.clock.frozen();
                        if !frozen {
                            srv.clock.set_frozen(true);
                        }
                        if let Some(host) = srv.lan.as_ref() {
                            let pkt = C::TickingState(play::TickingState {
                                rate: srv.clock.rate(),
                                frozen,
                            });
                            host.hub.broadcast_level(&pkt);
                        }
                        let post_fenced = send_owner_remote_fence(srv, post_fence);
                        (ok, frozen, pre_fenced, post_fenced, mat_us, srb_us)
                    } else {
                        srv.clock.set_frozen(srv_was_frozen);
                        (false, srv_was_frozen, false, false, 0, 0)
                    }
                })
                .unwrap_or((false, was_frozen, false, false, 0, 0))
        } else {
            let t_mat_0 = std::time::Instant::now();
            if let Some((snap, touched_unloaded, future_region_files)) =
                materialize_server_scrub(game, final_tick)
            {
                let mat_us = t_mat_0.elapsed().as_micros() as u64;
                let t_srb_0 = std::time::Instant::now();
                let _rb_guard = ApiRollbackCtxGuard::push(
                    rr_api::RollbackReason::ScrubCommit {
                        target_tick: final_tick,
                    },
                    pending_api_ov,
                );
                let ok = apply_timeline_snapshot_on_server(
                    game,
                    &snap,
                    RollbackOrigin::ScrubSnapshot {
                        target_tick: final_tick,
                        touched_unloaded,
                        future_region_files,
                    },
                );
                let srb_us = t_srb_0.elapsed().as_micros() as u64;
                if ok {
                    truncate_server_scrub_after(snap.game_time);
                }
                (ok, game.clock.frozen(), false, false, mat_us, srb_us)
            } else {
                (false, was_frozen, false, false, 0, 0)
            }
        };
        let srv_call_total_us = t_srv_call.elapsed().as_micros() as u64;
        let server_call_overhead_us = srv_call_total_us.saturating_sub(mat_us.saturating_add(srb_us));

        let mut fence_drain_us = 0;
        let mut crb_us = 0;
        let client_ui_us;
        let t_clean_start;
        if did_rollback {
            let t_fd = std::time::Instant::now();
            if game.remote.is_some() && pre_fenced {
                game.rreturn_drain_remote_until_fence(Some(pre_fence), true);
            }
            close_client_container_local(game);
            game.screen = super::super::Screen::Playing;
            if game.remote.is_some() {
                game.rreturn_drain_remote_until_fence(post_fenced.then_some(post_fence), false);
            }
            fence_drain_us = t_fd.elapsed().as_micros() as u64;
            let t_crb_0 = std::time::Instant::now();
            apply_client_level_rollback_with_origin(game, "scrub", anchor_dim);
            if let Some((tt, vo)) = anchor_clocks {
                game.texture_ticks = tt;
                game.visual_offset = vo;
            }
            crb_us = t_crb_0.elapsed().as_micros() as u64;
            SCRUB_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
            let t_ui_0 = std::time::Instant::now();
            let pol = resolve_local_client_policy(game, true);
            let client_hint = current_client_policy_hint(game, true);
            if !client_hint.skip_client_ui {
                if let Some(ui) = target_ui {
                    restore_client_ui_on_scrub_commit(game, &ui, &pol);
                }
            }
            if let Some(vfx) = target_visual_fx {
                restore_client_visual_fx_exact(game, &vfx, pol.player_potion_effects);
            }
            if let Some(vig) = target_vignette {
                game.screen_fx.vignette_brightness = vig;
            }
            if let Some(fl) = target_flash {
                game.flash = fl;
            }
            client_ui_us = t_ui_0.elapsed().as_micros() as u64;

            t_clean_start = std::time::Instant::now();
            if !apply_scrub_commit_continuity(game, final_tick, final_time, &pol, game.dim) {
                let player_breaker = game.remote.as_ref().map(|r| r.entity_id);
                with_scrub_ring(|ring| {
                    if let Some(frame) = ring
                        .find_frame_clone(final_tick)
                        .filter(|f| f.game_time == final_tick)
                    {
                        if let Some(bp) = frame
                            .break_progress()
                            .iter()
                            .find(|bp| Some(bp.breaker) == player_breaker || bp.breaker == -1)
                        {
                            let progress = (bp.stage as f32 + 0.5) / 10.0;
                            if let Some(r) = game.remote.as_mut() {
                                r.destroying = Some((bp.pos, 0, progress));
                                r.is_destroying = true;
                            }
                        }
                    }
                });
            }
            if !restored_frozen && let Some(server) = &game.integrated {
                let _ = server.call(|srv| {
                    srv.clock.set_frozen(false);
                });
            }
        } else {
            SCRUB_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
            let t_ui_0 = std::time::Instant::now();
            if let Some(anchor_state) = saved_anchor {
                restore_anchor_client_state(game, anchor_state);
            }
            client_ui_us = t_ui_0.elapsed().as_micros() as u64;
            t_clean_start = std::time::Instant::now();
            if !restored_frozen && let Some(server) = &game.integrated {
                let _ = server.call(|srv| {
                    srv.clock.set_frozen(false);
                });
            }
        }

        game.clock.set_frozen(restored_frozen);

        scrub_disk_truncate_after(final_tick);
        with_scrub_ring_mut(|r| {
            r.frames.retain(|f| f.game_time <= final_tick);
            r.prune_sealed_world_deltas();
            r.sealed_wd_lru.borrow_mut().clear();
            r.spilled_until_tick = r.spilled_until_tick.min(final_tick);
            r.sync_disk_segs_if_changed();
            r.unsealed_inline_frames = r
                .frames
                .iter()
                .filter(|f| matches!(f.particles, ParticleFrameRef::Inline(_)))
                .count();
            r.checkpoint_markers.retain(|&t| t <= final_tick);
            r.dim_markers.retain(|&(t, _)| t <= final_tick);
            r.damage_markers.retain(|&t| t <= final_tick);
            r.carried_sounds.clear();
            r.reference_chunks = (&*game.world.chunks).clone();
            r.last_world_revision = game.world.revision;
            r.last_chunks_membership_rev = game.world.chunks.membership_revision();
            r.last_chunks_touch_cursor = game.world.chunks.touch_cursor();
            r.last_dim = Some(game.dim);
            r.last_rollback_epoch = get_rollback_epoch();
            r.prune_dim_snapshots_to_frames(game.dim);
            r.gc_entity_pool();
        });
        truncate_client_continuity_after(final_tick);
        invalidate_preview_particle_cache();
        rrtl_truncate_client_after(final_tick);
        horizon_threads::release_free_memory();
        let cleanup_us = t_clean_start.elapsed().as_micros() as u64;
        let total_commit_us = t_commit_start.elapsed().as_micros() as u64;
        record_commit_perf(
            total_commit_us,
            preview_pose_us,
            mat_us,
            srb_us,
            server_call_overhead_us,
            fence_drain_us,
            crb_us,
            client_ui_us,
            cleanup_us,
        );

        let dt = (anchor - final_tick) as f64 / 20.0;
        let dt_str = format!("{:.1}", dt);
        if !current_client_policy_hint(game, true).silent_chat {
            mod_chat(game, &tr_args("message.rreturn.scrub.commit", &[&dt_str]));
        }
    } else {
        SCRUB_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
        if let Some(anchor_state) = saved_anchor {
            restore_anchor_client_state(game, anchor_state);
        }
        game.clock.set_frozen(was_frozen);
        if let Some(server) = &game.integrated {
            server.call(move |srv| {
                srv.clock.set_frozen(srv_was_frozen);
                if let Some(host) = srv.lan.as_ref() {
                    let pkt = C::TickingState(play::TickingState {
                        rate: srv.clock.rate(),
                        frozen: srv_was_frozen,
                    });
                    host.hub.broadcast_level(&pkt);
                    let rate = if srv_was_frozen { 0.0 } else { 1.0 };
                    broadcast_remote_guest_preview_env(
                        srv,
                        srv.world.game_time,
                        srv.world.day_time,
                        srv.world.weather.rain_level.1,
                        srv.world.weather.thunder_level.1,
                        rate,
                    );
                }
            });
        }
        with_scrub_ring_mut(|r| {
            r.sealed_wd_lru.borrow_mut().clear();
            r.reference_chunks = (&*game.world.chunks).clone();
            r.last_world_revision = game.world.revision;
            r.last_chunks_membership_rev = game.world.chunks.membership_revision();
            r.last_chunks_touch_cursor = game.world.chunks.touch_cursor();
            r.last_rollback_epoch = get_rollback_epoch();
        });
        rrtl_clear_client_lru();
    }
    game.reset_inventory_clicks();
    clear_sprint_on_commit(game);
    sync_pointer_capture_after_scrub(game);
    game.rreturn_sync_held_attack_use();
    game.rreturn_clear_mouse_deltas();
    if !game.rreturn_pointer_captured() {
        game.rreturn_set_cursor_pos(saved_real_cursor[0], saved_real_cursor[1]);
    }
    capture_last_commit_continuity(game);
}

pub fn cancel_scrub(game: &mut Game<'_>) {
    restore_scrub_real_cursor(game);
    let saved_real_cursor = game.cursor();
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }

    let anchor = s.anchor_tick;
    let abandoned_time = s.current_time;
    let applied = s.applied_block_tick;
    let was_frozen = s.was_frozen_before_scrub;
    let srv_was_frozen = s.server_was_frozen_before_scrub;
    s.active = false;
    SCRUB_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
    s.start_time = None;
    s.playback_speed = 0.0;
    s.last_frame_time = None;
    s.scroll_velocity = 0.0;
    s.jog_accel = 1.0;
    s.current_time = anchor as f64;
    s.target_time = anchor as f64;
    s.applied_block_tick = anchor;
    drop(s);

    game.extras.frame_partial_ticks = None;

    let same_dim_as_anchor = ANCHOR_STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|anchor_state| anchor_state.dim == game.dim)
    });
    if applied != anchor && same_dim_as_anchor {
        apply_block_rewind_to_game(game, applied, anchor);
    }

    let saved_anchor = ANCHOR_STATE.with(|cell| cell.borrow_mut().take());
    clear_preview_temp_chunks(game);
    reset_scrub_ui_preview_cache();
    reset_scrub_hud_state();
    reset_scrub_audio_tape(Some(game), false);
    cancel_pre_materialize_target();
    LAST_PREMAT_SENT.with(|cell| *cell.borrow_mut() = (i64::MIN, None));
    if let Some(anchor_state) = saved_anchor {
        restore_anchor_client_state(game, anchor_state);
    } else {
        apply_interpolated_poses_to_game(game, anchor as f64);
        game.extras.frame_partial_ticks = None;
    }
    game.reset_inventory_clicks();

    with_scrub_ring_mut(|r| {
        r.sealed_wd_lru.borrow_mut().clear();
        r.reference_chunks = (&*game.world.chunks).clone();
        r.last_world_revision = game.world.revision;
        r.last_chunks_membership_rev = game.world.chunks.membership_revision();
        r.last_chunks_touch_cursor = game.world.chunks.touch_cursor();
        r.last_rollback_epoch = get_rollback_epoch();
    });
    rrtl_clear_client_lru();

    game.clock.set_frozen(was_frozen);
    if let Some(server) = &game.integrated {
        server.call(move |srv| {
            srv.clock.set_frozen(srv_was_frozen);
            if let Some(host) = srv.lan.as_ref() {
                let pkt = C::TickingState(play::TickingState {
                    rate: srv.clock.rate(),
                    frozen: srv_was_frozen,
                });
                host.hub.broadcast_level(&pkt);
                let rate = if srv_was_frozen { 0.0 } else { 1.0 };
                broadcast_remote_guest_preview_env(
                    srv,
                    srv.world.game_time,
                    srv.world.day_time,
                    srv.world.weather.rain_level.1,
                    srv.world.weather.thunder_level.1,
                    rate,
                );
            }
        });
    }
    sync_pointer_capture_after_scrub(game);
    game.rreturn_sync_held_attack_use();
    game.rreturn_clear_mouse_deltas();
    if !game.rreturn_pointer_captured() {
        game.rreturn_set_cursor_pos(saved_real_cursor[0], saved_real_cursor[1]);
    }
    api_on_scrub_cancel(anchor, abandoned_time);
    mod_chat(game, &tr("message.rreturn.scrub.cancel"));
}

pub fn render_hud(game: &Game<'_>, draw: &mut horizon_client::hud::HudBatch) {
    if game.screen == super::super::Screen::Playing
        && game.sign_edit.is_none()
        && game.book.is_none()
    {
        draw_scrub_hud(game, draw);
    }
}