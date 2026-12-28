use super::super::{Dim, Game};
use super::benchmark::*;
use super::capture::capture_level_snapshot;
use super::det_rng::*;
use super::det_tnt_rng::restore_tnt_seq_snapshot;
use super::disk_persist::*;
use super::hydration::{hydrate_commit_from_disk_on_server, hydrate_slot_from_disk_on_server};
use super::restore_level::{
    apply_level_snapshot_in_place_opts, LevelRestoreDiff,
};
use super::restore_players::{restore_offline_files, restore_players_on_rollback};
use super::snapshots::*;
use super::storage::{
    commit_cp_dir, ensure_commit_tree_ready, restore_disk_files_for_commit_report,
    restore_disk_files_for_slot_report, slot_dir,
};
use super::tracker::loop_tracker;
use super::types::*;
use horizon_client::{
    bossbar::BossBars,
    fast_hash::FxHashSet,
};
use std::{
    collections::HashSet,
    fs,
    sync::Arc,
};

use super::restore_streaming::{
    rebuild_streaming_with_fresh_save, resolve_rollback_target_dim,
    restore_future_mca_and_streaming, sync_streaming_lit_from_world,
};

pub fn rollback_checkpoint_on_server(game: &mut Game<'_>) -> bool {
    rollback_checkpoint_on_server_opts(game, true)
}

pub fn rollback_checkpoint_on_server_opts(game: &mut Game<'_>, emit_log: bool) -> bool {
    let head_cid = with_state(|st| st.head_commit.clone())
        .or_else(|| rr_vcs::resolve_head_commit(&game.world_root));
    let Some(cid) = head_cid else {
        return false;
    };
    let ref_label = with_state(|st| st.active_ref_label());
    rollback_commit_on_server_opts(game, &cid, &ref_label, emit_log)
}

pub fn rollback_commit_on_server_opts(
    game: &mut Game<'_>,
    commit_id: &str,
    ref_label: &str,
    emit_log: bool,
) -> bool {
    let t_hydrate = std::time::Instant::now();
    let mut snap = match get_commit_snapshot_clone(commit_id) {
        Some(s) => s,
        None => {
            prepare_disk_for_commit_rollback(game, commit_id, true);
            match hydrate_commit_from_disk_on_server(game, commit_id) {
                Some(s) => s,
                None => return false,
            }
        }
    };

    let live_policy = with_state(|st| st.policy);
    let target_dim = resolve_rollback_target_dim(game, &snap, &live_policy, false);

    if !snap.levels.contains_key(&target_dim) {
        prepare_disk_for_commit_rollback(game, commit_id, true);
        if let Some(hydrated) = hydrate_commit_from_disk_on_server(game, commit_id) {
            snap = hydrated;
        }
    }
    bench_stage_hydrate(t_hydrate, t_hydrate.elapsed().as_nanos() as u64);

    apply_timeline_snapshot_on_server_opts(
        game,
        &snap,
        RollbackOrigin::Commit {
            commit_id,
            ref_label,
        },
        emit_log,
    )
}

pub fn checkout_and_rollback_on_server(
    game: &mut Game<'_>,
    spec: &str,
    prefer_branch: Option<&str>,
    emit_log: bool,
) -> Result<(rr_vcs::HeadState, String), String> {
    let resolved = rr_vcs::resolve_revision(&game.world_root, spec)?;
    let (next_head, target_cid, ref_label) = match resolved {
        rr_vcs::ResolvedRevision::Branch { name, commit } => {
            let cid = commit.ok_or_else(|| format!("Branch '{name}' has no commits yet."))?;
            (rr_vcs::HeadState::Branch { branch: name.clone() }, cid, name)
        }
        rr_vcs::ResolvedRevision::Commit { commit } => {
            let attach = prefer_branch.and_then(|b| {
                rr_vcs::resolve_commit_id(&game.world_root, b)
                    .ok()
                    .filter(|tip| tip == &commit)
                    .map(|_| b.to_owned())
            });
            match attach {
                Some(b) => (rr_vcs::HeadState::Branch { branch: b.clone() }, commit, b),
                None => {
                    let lbl = format!("#{}", rr_vcs::short_commit_id(&commit));
                    (rr_vcs::HeadState::Detached { commit: commit.clone() }, commit, lbl)
                }
            }
        }
    };
    if !rollback_commit_on_server_opts(game, &target_cid, &ref_label, emit_log) {
        return Err(format!("Failed to load commit '{}'.", rr_vcs::short_commit_id(&target_cid)));
    }
    rr_vcs::write_head(&game.world_root, &next_head)
        .map_err(|e| format!("Failed to update HEAD: {e}"))?;
    let cid_out = target_cid.clone();
    let head_out = next_head.clone();
    with_state_mut(|st| st.sync_head(next_head, Some(target_cid)));
    Ok((head_out, cid_out))
}

pub fn rollback_slot_checkpoint_on_server(game: &mut Game<'_>, slot: &str) -> bool {
    rollback_slot_checkpoint_on_server_opts(game, slot, true)
}

pub fn rollback_slot_checkpoint_on_server_opts(
    game: &mut Game<'_>,
    slot: &str,
    emit_log: bool,
) -> bool {
    let clean = slot.trim();
    if clean == "__bench_tmp__"
        && let Some(snap) = get_commit_snapshot_clone(clean)
    {
        return apply_timeline_snapshot_on_server_opts(
            game,
            &snap,
            RollbackOrigin::Commit {
                commit_id: clean,
                ref_label: clean,
            },
            emit_log,
        );
    }
    if clean.is_empty() || clean == "default" {
        return rollback_checkpoint_on_server(game);
    }
    if let Ok(cid) = rr_vcs::resolve_commit_id(&game.world_root, clean) {
        return rollback_commit_on_server_opts(game, &cid, clean, emit_log);
    }
    if rr_vcs::read_commit(&game.world_root, clean).is_some()
        || get_commit_snapshot_clone(clean).is_some()
    {
        return rollback_commit_on_server_opts(game, clean, clean, emit_log);
    }
    false
}


pub fn apply_timeline_snapshot_on_server(
    game: &mut Game<'_>,
    snap: &TimelineSnapshot,
    origin: RollbackOrigin<'_>,
) -> bool {
    apply_timeline_snapshot_on_server_opts(game, snap, origin, true)
}

pub fn apply_timeline_snapshot_on_server_opts(
    game: &mut Game<'_>,
    snap: &TimelineSnapshot,
    origin: RollbackOrigin<'_>,
    emit_log: bool,
) -> bool {
    let t_start = std::time::Instant::now();
    mark_det_rng_server_thread(true);
    clear_det_rng_transient_caches();
    let is_scrub = matches!(origin, RollbackOrigin::ScrubSnapshot { .. });
    let live_policy_raw = with_state(|st| if is_scrub { st.scrub_policy } else { st.policy });
    let prelim_dim = resolve_rollback_target_dim(game, snap, &live_policy_raw, is_scrub);
    let pending_death = with_state(|st| st.pending_death_rollback);
    let (api_reason, api_init_ov) = current_rollback_ctx(
        is_scrub,
        snap.game_time,
        pending_death.is_some(),
        pending_death,
    );
    let (orig_cid, orig_ref) = match origin {
        RollbackOrigin::Commit {
            commit_id,
            ref_label,
        } => (commit_id, ref_label),
        RollbackOrigin::ScrubSnapshot { .. } => ("scrub", "scrub"),
    };
    let (eff_slot_str, dim_override, api_overrides) = match api_before_rollback(
        game,
        &api_reason,
        orig_ref,
        snap.game_time,
        prelim_dim.id(),
        is_scrub,
        api_init_ov,
    ) {
        Ok(res) => res,
        Err(_) => {
            api_after_rollback(
                &api_reason,
                orig_ref,
                snap.game_time,
                prelim_dim.id(),
                is_scrub,
                false,
                0,
                0,
                0.0,
            );
            return false;
        }
    };
    let (alt_snap, alt_cid) = if !is_scrub && eff_slot_str != orig_ref && eff_slot_str != orig_cid {
        let resolved_cid = rr_vcs::resolve_commit_id(&game.world_root, &eff_slot_str)
            .unwrap_or_else(|_| eff_slot_str.clone());
        let loaded = get_commit_snapshot_clone(&resolved_cid).or_else(|| {
            prepare_disk_for_commit_rollback(game, &resolved_cid, true);
            hydrate_commit_from_disk_on_server(game, &resolved_cid)
        });
        if loaded.is_none() {
            api_after_rollback(
                &api_reason,
                &eff_slot_str,
                snap.game_time,
                prelim_dim.id(),
                is_scrub,
                false,
                0,
                0,
                0.0,
            );
            return false;
        }
        (loaded, resolved_cid)
    } else {
        (None, orig_cid.to_owned())
    };
    let snap = alt_snap.as_deref().unwrap_or(snap);
    let origin = if !is_scrub {
        RollbackOrigin::Commit {
            commit_id: alt_cid.as_str(),
            ref_label: eff_slot_str.as_str(),
        }
    } else {
        origin
    };
    let plan = Arc::new(ApiExecutionPlan::build(
        live_policy_raw,
        is_scrub,
        matches!(api_reason, rr_api::RollbackReason::DeathRollback { .. }),
        Some(&api_overrides),
    ));
    let _plan_guard = ApiActivePlanGuard::push(Arc::clone(&plan));
    let policy = &plan.ext_policy.core;
    let ext = &plan.ext_policy;

    let prev_dim = game.dim;
    bench_begin_fast(true, snap.game_time);

    let disk_changed = current_chunk_unload_epoch() != snap.disk_unload_epoch
        || current_world_disk_mutation_epoch() != snap.disk_mutation_epoch;
    let need_disk_restore = match origin {
        RollbackOrigin::Commit { .. } => !snap.disk_restored || disk_changed,
        RollbackOrigin::ScrubSnapshot { .. } => false,
    };

    let t_flush = std::time::Instant::now();
    if let RollbackOrigin::Commit { commit_id, .. } = origin {
        prepare_disk_for_commit_rollback(game, commit_id, need_disk_restore);
    }
    if need_disk_restore {
        let _ = game.save.flush();
        for parked in game.levels.parked.values() {
            let _ = parked.save.flush();
        }
    }
    if !game.world.loaded_entities.is_empty() {
        game.world.loaded_entities.clear();
    }
    bench_accum(Phase::FlushSave, t_flush);

    let fallback_dim = resolve_rollback_target_dim(game, snap, policy, is_scrub);
    let target_dim = api_resolve_rollback_dim_with_plan(
        game,
        snap.levels.contains_key(&fallback_dim),
        fallback_dim,
        &plan,
        dim_override,
    );

    let (need_force_disk, is_hot_rollback, _disk_files_changed, disk_mca_changed) = match origin {
        RollbackOrigin::Commit { commit_id, .. } => {
            let need_force = !snap.disk_restored;
            let is_hot = game.dim == target_dim
                && snap.levels.contains_key(&game.dim)
                && !need_disk_restore;
            if need_disk_restore {
                let t_disk = std::time::Instant::now();
                let rep = restore_disk_files_for_commit_report(&game.world_root, commit_id, need_force);
                bench_accum(Phase::RestoreDiskFiles, t_disk);
                (need_force, is_hot, rep.changed, rep.mca_changed)
            } else {
                (false, is_hot, 0, false)
            }
        }
        RollbackOrigin::ScrubSnapshot { .. } => (false, true, 0, false),
    };

    bench_add_players(snap.guests.len());

    let t_globals = std::time::Instant::now();
    if policy.world_time {
        game.world.game_time = snap.game_time;
        game.world.day_time = snap.day_time;
        game.ui.clock.rate = snap.time_rate;
        game.ui.clock.partial = snap.time_partial;
        game.ui.clock.paused = snap.time_paused;
        game.ui.command_clocks = snap.command_clocks.clone();
    }
    if policy.world_weather {
        game.world.weather = snap.weather;
    }
    if ext.core.server_game_rules || plan.has_globals {
        api_apply_selective_gamerules(&mut game.ui.rules, &snap.rules, &plan);
        if ext.core.server_game_rules {
            game.world.health_rules = snap.health_rules;
            let _ = game.clock.stop_sprint();
            let _ = game.clock.stop_step();
            game.clock.set_frozen_ticks_to_run(0);
            game.clock.set_rate(snap.clock_rate);
            game.clock.set_frozen(snap.clock_frozen);
        }
        game.sync_rules();
    }
    if ext.det_rng && snap.det_rng_uniquifier != 0 {
        set_det_rng_uniquifier(snap.det_rng_uniquifier);
    }
    if ext.det_rng {
        restore_tnt_seq_snapshot(&snap.tnt_seq);
        let u = if snap.det_rng_uniquifier != 0 {
            snap.det_rng_uniquifier
        } else {
            game.level.seed ^ snap.game_time.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64)
        };
        let _ = horizon_client::random_source::set_thread_uniquifier(u);
    }
    if need_disk_restore {
        game.portals = Default::default();
        game.load_portal_arrivals();
    } else {
        game.portals.player = Default::default();
        game.portals.before.clear();
        game.portals.entities.clear();
        game.portals.carried_motion.clear();
        game.portals.carried_cooldown.clear();
        game.portals.carried_at.clear();
        game.portals.sections = Default::default();
    }
    let locator = game.end.locator();
    game.end = Default::default();
    game.end.set_locator(locator);
    if policy.entities_presence {
        game.portals.entities = snap.portals_entities.clone();
        game.end
            .rreturn_set_gateway_cooldowns(&snap.end_gateway_cooldowns);
    }
    game.server_trips.clear();
    game.teleport_notes.clear();
    game.spawn_wait.clear();
    game.watched_vehicles.clear();
    game.clear_game_tests();
    game.xp_delay = 0;
    if policy.world_difficulty {
        game.ui.difficulty = snap.difficulty;
        game.level.set_difficulty(snap.difficulty);
        game.level.difficulty_locked = snap.difficulty_locked;
        game.sync_rules();
    }
    if policy.world_spawn {
        game.level.world_spawn = snap.world_spawn;
        game.level.world_spawn_angle = snap.world_spawn_angle;
    }
    if policy.server_world_border {
        game.border = snap.border.clone();
    }
    if ext.core.world_scoreboard || ext.command_storage || ext.stopwatches || plan.has_globals {
        if ext.core.world_scoreboard {
            if need_disk_restore {
                game.load_scoreboard();
            } else {
                game.score.loaded = true;
            }
        }
        api_apply_selective_scoreboard(&mut game.score.board, &snap.scoreboard, &plan);
        let cp_slot_dir_opt = match origin {
            RollbackOrigin::Commit { commit_id, .. } if need_disk_restore => {
                let _ = ensure_commit_tree_ready(&game.world_root, commit_id);
                Some(commit_cp_dir(&game.world_root, commit_id))
            }
            _ => None,
        };
        if let Some(storage) = &snap.command_storage {
            api_apply_selective_command_storage(&mut game.score.storage, storage, &plan);
        } else if let Some(ref cp_dir) = cp_slot_dir_opt {
            let disk_storage = horizon_client::command_storage::CommandStorage::load(cp_dir);
            api_apply_selective_command_storage(&mut game.score.storage, &disk_storage, &plan);
        }
        api_apply_selective_stopwatches(
            &game.world_root,
            &mut game.score.stopwatches,
            snap.stopwatches_elapsed.as_ref(),
            cp_slot_dir_opt.as_deref(),
            &plan,
        );
        game.sync_score_registries();
    }
    bench_accum(Phase::ServerGlobals, t_globals);
    let globals_ms = (std::time::Instant::now() - t_globals).as_secs_f64() * 1000.0;

    let t_bosses = std::time::Instant::now();
    api_apply_selective_bossbars(game, &snap.bossbars, need_disk_restore, &plan);
    if policy.world_dragon_fight {
        if matches!(origin, RollbackOrigin::Commit { .. }) && need_disk_restore {
            let fight_path = fight_dat_path(&game.world_root);
            if let Some(bytes) = &snap.dragon_fight_dat {
                if let Some(parent) = fight_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(&fight_path, bytes);
            } else if snap.fight_tag.is_none() {
                let _ = fs::remove_file(&fight_path);
            }
        }
        if let Some(ftag) = &snap.fight_tag {
            game.fight = super::super::dragon::Fight::rreturn_unpack(ftag);
        } else {
            game.fight = Default::default();
        }
    }

    if ext.sculk {
        game.sculk.tracker = snap.sculk_tracker;
        game.sculk.tracker_loaded = true;
        game.sculk.darkness = snap.sculk_darkness;
    }
    if ext.advancements {
        game.adv.toasts.clear();
        game.adv.last_inventory = None;
        game.adv.levitation = None;
        game.adv.marks = Default::default();
        game.adv.changed.clear();
        game.adv.unlocked.clear();
        game.adv.announced.clear();
    }
    let mut restored_next = snap.next_entity.max(other_dims_entity_ceiling(target_dim));
    if !policy.entities_presence || plan.has_entities {
        restored_next = restored_next.max(game.next_entity);
    }
    if let Some(host) = game.lan.as_ref() {
        for g in host.hub.guests.as_slice() {
            if g.entity_id >= 0 {
                restored_next = restored_next.max(g.entity_id as u32);
            }
        }
    }
    bump_session_entity_ceiling(restored_next, target_dim);
    game.next_entity = restored_next;
    game.ticked_entities_through = if policy.entities_presence && !plan.has_entities {
        snap.ticked_entities_through.max(restored_next)
    } else {
        game.ticked_entities_through
            .max(snap.ticked_entities_through)
            .max(restored_next)
    };
    game.rreturn_restore_ordered_state(&snap.ordered_state);
    game.creatures.cat.next_tick = snap.cat_tick;
    game.stats.rreturn_set_phantom_tick(snap.phantom_tick);
    game.rreturn_set_patrol_next_tick(snap.patrol_next_tick);
    set_village_siege(snap.village_siege);
    set_trader_tick_delay(snap.trader_tick_delay);
    game.level.player_extra = snap.player_extra.clone();
    game.creatures.shoulder_time = snap.shoulder_time.clone();
    if policy.entities_presence {
        if !game.fangs.list.is_empty() || !snap.fangs.is_empty() {
            game.fangs.list.clone_from(&snap.fangs);
        }
        if !game.ominous_spawners.is_empty() || !snap.ominous_spawners.is_empty() {
            game.ominous_spawners.clear();
            let saved_next = game.next_entity;
            for (oid, onbt) in &snap.ominous_spawners {
                game.load_ominous_item_spawner(onbt.clone());
                let last_idx = game.ominous_spawners.len().saturating_sub(1);
                if !game.ominous_spawners.is_empty() {
                    game.ominous_spawners.update(last_idx, |last| {
                        last.id = *oid;
                    });
                }
            }
            game.next_entity = saved_next;
        }
        if !game.portals.entities.is_empty() || !snap.portals_entities.is_empty() {
            game.portals.entities = snap.portals_entities.clone();
        }
        game.end
            .rreturn_set_gateway_cooldowns(&snap.end_gateway_cooldowns);
    }
    game.contact_drops = 0..0;
    if !game.lectern_pulses.is_empty() || !snap.lectern_pulses.is_empty() {
        game.lectern_pulses = snap.lectern_pulses.clone();
    }
    if !game.player_beds.is_empty() || !snap.player_beds.is_empty() {
        game.player_beds = snap.player_beds.clone();
    }
    game.sleep_seen = snap.sleep_seen;
    if !game.lead_killers.is_empty() || !snap.lead_killers.is_empty() {
        game.lead_killers = snap.lead_killers.clone();
    }
    if policy.block_entities && (!game.lid_openers.is_empty() || !snap.lid_openers.is_empty()) {
        game.lid_openers = snap.lid_openers.clone();
    }
    if !plan.has_attachments {
        if ext.entity_attachments
            && (!game.entity_attachments.is_empty() || !snap.entity_attachments.is_empty())
        {
            game.entity_attachments = snap.entity_attachments.clone();
        }
        if ext.player_attachments {
            game.player_state
                .attachments
                .clone_from(&snap.player_attachments);
        }
        if ext.guest_attachments
            && let Some(host) = game.lan.as_mut()
        {
            host.hub.guests.update_all(|g| {
                if let Some(att) = snap.guest_attachments.get(&g.uuid) {
                    *g.attachments = att.clone();
                }
            });
        }
    } else {
        if ext.entity_attachments || plan.has_attachments {
            let cur_ids: Vec<u32> = game
                .entity_attachments
                .keys()
                .chain(snap.entity_attachments.keys())
                .copied()
                .collect();
            let mut next_att = FxHashMap::default();
            for eid in cur_ids {
                if next_att.contains_key(&eid) {
                    continue;
                }
                let live_a = game
                    .entity_attachments
                    .get(&eid)
                    .cloned()
                    .unwrap_or_default();
                let snap_a = snap
                    .entity_attachments
                    .get(&eid)
                    .cloned()
                    .unwrap_or_default();
                let merged = api_merge_attachments(
                    &live_a,
                    &snap_a,
                    rr_api::AttachmentHolderKind::Entity,
                    target_dim.id(),
                    None,
                    None,
                    game.persist.uuids.get(&eid).copied().map(uuid_i32x4_to_u128),
                    ext.entity_attachments,
                    &plan,
                );
                if !merged.to_nbt().is_empty() {
                    next_att.insert(eid, merged);
                }
            }
            game.entity_attachments = next_att;
        }
        let owner_uuid = game
            .lan
            .as_ref()
            .and_then(|h| h.owner.as_ref().map(|o| o.uuid));
        let merged_player = api_merge_attachments(
            &game.player_state.attachments,
            &snap.player_attachments,
            rr_api::AttachmentHolderKind::Player,
            target_dim.id(),
            None,
            None,
            owner_uuid,
            ext.player_attachments,
            &plan,
        );
        *game.player_state.attachments = merged_player;
        if let Some(host) = game.lan.as_mut() {
            let dim_str = target_dim.id();
            host.hub.guests.update_all(|g| {
                let snap_att = snap
                    .guest_attachments
                    .get(&g.uuid)
                    .cloned()
                    .unwrap_or_default();
                let merged = api_merge_attachments(
                    &g.attachments,
                    &snap_att,
                    rr_api::AttachmentHolderKind::Guest,
                    dim_str,
                    None,
                    None,
                    Some(g.uuid),
                    ext.guest_attachments,
                    &plan,
                );
                *g.attachments = merged;
            });
        }
    }
    if policy.player_stats {
        game.stats.events.clear();
    }
    if api_apply_selective_scheduled(&mut game.fns.schedule, &snap.scheduled_events, &plan) {
        game.sync_schedule_registry();
    }
    if !game.cmds.post_effects.is_empty() || !snap.cmd_post_effects.is_empty() {
        game.cmds.post_effects = snap.cmd_post_effects.clone();
    }
    game.exec = Default::default();
    game.maps = Default::default();
    game.rand_sequences = (*snap.rand_sequences).clone();

    if ext.wandering_trader {
        match &origin {
            RollbackOrigin::Commit { .. } if need_disk_restore => {
                let trader_path = trader_dat_path(&game.world_root);
                if let Some(bytes) = &snap.trader_dat {
                    if let Some(parent) = trader_path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let _ = fs::write(&trader_path, bytes);
                } else if snap.trader_tag.is_none() {
                    let _ = fs::remove_file(&trader_path);
                }
                if snap.trader_tag.is_some() || snap.trader_dirty {
                    game.rreturn_restore_trader_scrub(
                        snap.trader_tag.as_ref(),
                        None,
                        snap.trader_tick_delay,
                        snap.trader_dirty,
                    );
                } else {
                    game.rreturn_restore_trader_disk(snap.trader_tick_delay);
                }
            }
            RollbackOrigin::Commit { .. } | RollbackOrigin::ScrubSnapshot { .. } => {
                game.rreturn_restore_trader_scrub(
                    snap.trader_tag.as_ref(),
                    None,
                    snap.trader_tick_delay,
                    snap.trader_dirty,
                );
            }
        }
    }
    bench_accum(Phase::Bosses, t_bosses);

    let live_center = game
        .player
        .as_ref()
        .map(|p| ((p.position.x.floor() as i32) >> 4, (p.position.z.floor() as i32) >> 4))
        .or_else(|| {
            let owner_uuid = game.serving.as_ref().map(|s| s.owner);
            game.lan.as_ref().and_then(|lan| {
                owner_uuid
                    .and_then(|u| lan.hub.guests.iter().find(|g| g.uuid == u))
                    .or_else(|| lan.hub.guests.first())
                    .map(|g| ((g.position[0].floor() as i32) >> 4, (g.position[2].floor() as i32) >> 4))
            })
        })
        .unwrap_or(game.streaming.center);
    let restored_center = {
        let owner_uuid = game.serving.as_ref().map(|s| s.owner);
        let guest_pos = owner_uuid
            .and_then(|u| snap.guests.get(&u))
            .filter(|g| Dim::from_id(&g.dimension) == target_dim)
            .or_else(|| {
                snap.guests
                    .values()
                    .find(|g| Dim::from_id(&g.dimension) == target_dim)
            })
            .map(|g| g.position);
        guest_pos.map(|pos| ((pos[0].floor() as i32) >> 4, (pos[2].floor() as i32) >> 4))
    };

    let (deleted_region_files, need_streaming_rebuild) = restore_future_mca_and_streaming(
        game,
        snap,
        &origin,
        policy,
        target_dim,
        need_disk_restore,
        is_hot_rollback,
        disk_mca_changed,
        is_scrub,
        live_center,
        restored_center,
    );

    if game.dim != target_dim {
        let _ = game.enter_level(target_dim);
    }

    let saved_dims: HashSet<Dim> = snap.levels.keys().copied().collect();
    game.levels.parked.retain(|dim, _| saved_dims.contains(dim));
    for parked in game.levels.parked.values_mut() {
        if policy.server_world_border {
            parked.border_sent = None;
        }
        parked.lan_states.clear();
    }

    let other_dims: Vec<Dim> = snap
        .levels
        .keys()
        .copied()
        .filter(|&d| d != target_dim)
        .collect();

    let mut acc_blocks_ms = 0.0;
    let mut acc_containers_ms = 0.0;
    let mut acc_entities_ms = 0.0;

    for dim in other_dims {
        if let Some(level_snap) = snap.levels.get(&dim)
            && game.enter_level(dim).is_ok()
        {
            let dim_rebuilt = disk_mca_changed || deleted_region_files;
            if dim_rebuilt {
                let t_stream = std::time::Instant::now();
                game.streaming.abort_generation();
                rebuild_streaming_with_fresh_save(game, dim);
                bench_accum(Phase::SaveDirStreaming, t_stream);
            }
            let diff = apply_level_snapshot_in_place_opts(
                game,
                dim,
                level_snap,
                policy,
                snap.game_time,
                is_scrub,
                need_disk_restore,
                need_streaming_rebuild || dim_rebuilt,
            );
            let touched_chunks = if need_streaming_rebuild || dim_rebuilt {
                sync_streaming_lit_from_world(game)
            } else {
                if !diff.removed_chunks.is_empty() {
                    let gone: FxHashSet<(i32, i32)> =
                        diff.removed_chunks.iter().copied().collect();
                    game.streaming.forget_columns(&mut game.world, &gone);
                    let _ = game.streaming.release_columns(diff.removed_chunks.iter().copied());
                }
                sync_streaming_lit_for_chunks(game, &diff.changed_chunks)
            };
            if touched_chunks {
                let cur = game.world.chunks.touch_cursor();
                RESTORE_COW_CACHE.with(|c| {
                    if let Some(e) = c.borrow_mut().get_mut(&dim) {
                        e.chunk_cursor = Some(cur);
                    }
                });
                CAPTURE_COW_CACHE.with(|c| {
                    if let Some(e) = c.borrow_mut().get_mut(&dim) {
                        e.chunk_cursor = Some(cur);
                    }
                });
            }
            acc_blocks_ms += diff.blocks_ms;
            acc_containers_ms += diff.containers_ms;
            acc_entities_ms += diff.entities_ms;
        }
    }
    if game.dim != target_dim {
        let _ = game.enter_level(target_dim);
    }

    let mut active_diff: Option<LevelRestoreDiff> = None;
    if let Some(level_snap) = snap.levels.get(&target_dim) {
        let diff = apply_level_snapshot_in_place_opts(
            game,
            target_dim,
            level_snap,
            policy,
            snap.game_time,
            is_scrub,
            need_disk_restore,
            need_streaming_rebuild,
        );
        acc_blocks_ms += diff.blocks_ms;
        acc_containers_ms += diff.containers_ms;
        acc_entities_ms += diff.entities_ms;
        let touched_chunks = if need_streaming_rebuild {
            sync_streaming_lit_from_world(game)
        } else {
            if !diff.removed_chunks.is_empty() {
                let gone: FxHashSet<(i32, i32)> = diff.removed_chunks.iter().copied().collect();
                game.streaming.forget_columns(&mut game.world, &gone);
                let _ = game.streaming.release_columns(diff.removed_chunks.iter().copied());
            }
            sync_streaming_lit_for_chunks(game, &diff.changed_chunks)
        };
        if touched_chunks {
            let cur = game.world.chunks.touch_cursor();
            RESTORE_COW_CACHE.with(|c| {
                if let Some(e) = c.borrow_mut().get_mut(&target_dim) {
                    e.chunk_cursor = Some(cur);
                }
            });
            CAPTURE_COW_CACHE.with(|c| {
                if let Some(e) = c.borrow_mut().get_mut(&target_dim) {
                    e.chunk_cursor = Some(cur);
                }
            });
        }
        active_diff = Some(diff);
    } else {
        let (px, pz) = game
            .player
            .as_ref()
            .map(|p| ((p.position.x as i32) >> 4, (p.position.z as i32) >> 4))
            .or_else(|| {
                game.lan
                    .as_ref()
                    .and_then(|h| h.hub.guests.first())
                    .map(|g| ((g.position[0] as i32) >> 4, (g.position[2] as i32) >> 4))
            })
            .or_else(|| {
                snap.guests.values().next().map(|g| ((g.position[0] as i32) >> 4, (g.position[2] as i32) >> 4))
            })
            .unwrap_or((0, 0));

        let mut candidate_chunks = game.world.modified.clone();
        for dz in -3..=3 {
            for dx in -3..=3 {
                candidate_chunks.insert((px + dx, pz + dz));
            }
        }

        for (cx, cz) in candidate_chunks {
            if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)) {
                if let Some(disk_chunk) = game.save.load(cx, cz, game.pack.assets.registry, game.res.biomes()) {
                    let min_y = disk_chunk.min_y();
                    let mut chunk_diff = false;
                    for (s_idx, disk_sec) in disk_chunk.sections.iter().enumerate() {
                        let Some(live_sec) = live_chunk.sections.get(s_idx) else {
                            continue;
                        };
                        if disk_sec.blocks == live_sec.blocks {
                            continue;
                        }
                        chunk_diff = true;
                        let y_base = min_y + (s_idx as i32) * 16;
                        let x_base = cx * 16;
                        let z_base = cz * 16;
                        for sy in 0..16 {
                            for sz in 0..16 {
                                for sx in 0..16 {
                                    let idx = ((sy << 8) | (sz << 4) | sx) as usize;
                                    let want = disk_sec.get(idx);
                                    if live_sec.get(idx) != want {
                                        let pos = (x_base + sx, y_base + sy, z_base + sz);
                                        if let Some(log) = game.world.block_log.as_mut() {
                                            log.push(pos);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if chunk_diff {
                        game.world.chunks.insert((cx, cz), Arc::new(disk_chunk));
                    }
                }
            }
        }
        game.world.modified.clear();
        sync_streaming_lit_from_world(game);
    }

    let t_player = std::time::Instant::now();
    restore_players_on_rollback(game, snap, policy, prev_dim, target_dim, is_scrub);
    {
        let restored_pos = game
            .player
            .as_ref()
            .map(|p| [p.position.x, p.position.y, p.position.z])
            .or_else(|| {
                let owner_uuid = game.serving.as_ref().map(|s| s.owner)?;
                game.lan.as_ref().and_then(|lan| {
                    lan.hub
                        .guests
                        .iter()
                        .find(|g| g.uuid == owner_uuid && Dim::from_id(&g.dimension) == target_dim)
                        .map(|g| g.position)
                })
            });
        if let Some(pos) = restored_pos {
            game.streaming.center = ((pos[0].floor() as i32) >> 4, (pos[2].floor() as i32) >> 4);
        }
        game.lan_update_streaming();
        game.update_chunk_tickets();
    }
    if ext.det_rng && snap.det_rng_uniquifier != 0 {
        set_det_rng_uniquifier(snap.det_rng_uniquifier);
        let _ = horizon_client::random_source::set_thread_uniquifier(snap.det_rng_uniquifier);
    }
    if ext.det_rng {
        restore_tnt_seq_snapshot(&snap.tnt_seq);
    }
    bench_accum(Phase::PlayersOnline, t_player);
    let player_ms = (std::time::Instant::now() - t_player).as_secs_f64() * 1000.0;

    let t_cs = std::time::Instant::now();
    let (commit_cache_key, ref_label_key) = match origin {
        RollbackOrigin::Commit {
            commit_id,
            ref_label,
        } => {
            if need_disk_restore || need_force_disk || !snap.levels.contains_key(&target_dim) {
                let mut updated = (*snap).clone();
                updated.disk_restored = true;
                updated.disk_unload_epoch = current_chunk_unload_epoch();
                updated.disk_mutation_epoch = current_world_disk_mutation_epoch();
                if !updated.levels.contains_key(&target_dim) {
                    updated
                        .levels
                        .insert(target_dim, capture_level_snapshot(game, target_dim));
                }
                set_commit_snapshot(commit_id, Arc::new(updated));
            }
            (commit_id, ref_label)
        }
        RollbackOrigin::ScrubSnapshot { .. } => ("scrub", "scrub"),
    };

    let active_chunks_arc = if plan.needs_selective_chunk_blocks() || !policy.blocks || !policy.biomes {
        Arc::new((&*game.world.chunks).clone())
    } else {
        snap.levels
            .get(&game.dim)
            .map(|l| Arc::clone(&l.chunks))
            .unwrap_or_else(|| Arc::new((&*game.world.chunks).clone()))
    };
    let (changed_hint, removed_hint, chunks_changed, sections_changed) = match active_diff {
        Some(diff) => {
            let cc = diff.changed_chunks.len();
            let sc = diff.sections_changed;
            let use_hints = !diff.full_rescan && !need_streaming_rebuild;
            let ch = use_hints.then(|| Arc::new(diff.changed_chunks));
            let rh = use_hints.then(|| Arc::new(diff.removed_chunks));
            (ch, rh, cc, sc)
        }
        None => (None, None, 0, 0),
    };
    let client_snap = Arc::new(ClientBlockSnapshot {
        dim: game.dim,
        chunks: active_chunks_arc,
        changed_hint,
        removed_hint,
    });
    set_client_commit_snapshot(commit_cache_key, client_snap);
    bump_rollback_epoch();
    publish_client_policy_hint(get_rollback_epoch(), &plan);
    api_restore_custom_states(game, ref_label_key, &api_reason, snap, is_scrub);
    bench_accum(Phase::ClientSnapUpdate, t_cs);

    let hydrate_ns = bench_phase_ns(Phase::HydrateSnapshot);
    let flush_save_ns = bench_phase_ns(Phase::FlushSave);
    let disk_files_ns = bench_phase_ns(Phase::RestoreDiskFiles);
    let streaming_ns = bench_phase_ns(Phase::SaveDirStreaming);
    let globals_ns = bench_phase_ns(Phase::ServerGlobals);
    let bosses_ns = bench_phase_ns(Phase::Bosses);
    let future_mca_ns = bench_phase_ns(Phase::FutureMca);
    let blocks_ns = bench_phase_ns(Phase::ChunkBlocks);
    let containers_ns = bench_phase_ns(Phase::ChunkBeLoad);
    let ticks_ns = bench_phase_ns(Phase::BlockTicks);
    let entities_ns = bench_phase_ns(Phase::SpawnNbt);
    let sculk_ns = bench_phase_ns(Phase::SculkReset);
    let player_ns = bench_phase_ns(Phase::PlayersOnline);
    let client_snap_ns = bench_phase_ns(Phase::ClientSnapUpdate);
    let exec_ns = t_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
    let total_ns = exec_ns.saturating_add(hydrate_ns);
    let accounted_ns = hydrate_ns
        .saturating_add(flush_save_ns)
        .saturating_add(disk_files_ns)
        .saturating_add(streaming_ns)
        .saturating_add(globals_ns)
        .saturating_add(bosses_ns)
        .saturating_add(future_mca_ns)
        .saturating_add(blocks_ns)
        .saturating_add(containers_ns)
        .saturating_add(ticks_ns)
        .saturating_add(entities_ns)
        .saturating_add(sculk_ns)
        .saturating_add(player_ns)
        .saturating_add(client_snap_ns);
    let other_ns = total_ns.saturating_sub(accounted_ns);
    let hydrate_ms = hydrate_ns as f64 / 1_000_000.0;
    let total_ms = total_ns as f64 / 1_000_000.0;
    let chunks_total = game.world.chunks.len();
    let mobs = game.mobs.len();

    let bench = RollbackBenchmark {
        total_ms,
        hydrate_ms,
        globals_ms,
        blocks_ms: acc_blocks_ms,
        containers_ms: acc_containers_ms,
        entities_ms: acc_entities_ms,
        player_ms,
        total_ns,
        hydrate_ns,
        flush_save_ns,
        disk_files_ns,
        streaming_ns,
        globals_ns,
        bosses_ns,
        future_mca_ns,
        blocks_ns,
        containers_ns,
        ticks_ns,
        entities_ns,
        sculk_ns,
        player_ns,
        client_snap_ns,
        other_ns,
        chunks_total,
        chunks_changed,
        sections_changed,
        mobs,
        is_hot_ram: !need_disk_restore && !need_streaming_rebuild,
        disk_restored: need_disk_restore,
    };

    with_state_mut(|st| {
        st.last_save_tick = snap.game_time;
        st.pending_death_rollback = None;
        st.current_intensity = 0.0;
        st.peak_intensity = 0.0;
        st.relax_ticks = 0;
        st.last_benchmark = Some(bench);
    });

    let _ = bench_close_silent();
    enqueue_rollback_bench_log(&game.world_root, ref_label_key, bench, emit_log);

    if let Ok(mut tr) = loop_tracker().write() {
        tr.on_rollback(snap.game_time);
    }
    clear_death_intercept_dedup();
    api_after_rollback(
        &api_reason,
        ref_label_key,
        snap.game_time,
        target_dim.id(),
        is_scrub,
        true,
        chunks_changed,
        mobs,
        total_ms,
    );

    true
}
