use super::super::{Dim, Game};
use super::benchmark::*;
use super::det_rng::*;
use super::disk_persist::*;
use super::policy::*;
use super::scrub_server_diff::chunk_ticks_eq;
use super::snapshots::*;
use super::types::*;
use horizon_client::{
    chunk::Chunk,
    containers::BlockEntity,
    fast_hash::{FxHashMap, FxHashSet},
    join_seq::{JoinList, ListStamp},
    save::block_entity_encode,
};
use horizon_core::{
    nbt::Tag,
    position::ChunkPos,
    ticks::ChunkTicks,
};
use horizon_world::registry::BlockStateId;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    sync::Arc,
};

use super::restore_level_chunks::restore_level_chunks_and_biomes;
use super::restore_level_state::{restore_level_be_and_ticks, restore_level_raids};

pub struct LevelRestoreDiff {
    pub blocks_ms: f64,
    pub containers_ms: f64,
    pub entities_ms: f64,
    pub changed_chunks: Vec<(i32, i32)>,
    pub removed_chunks: Vec<(i32, i32)>,
    pub blocks_changed: usize,
    pub sections_changed: usize,
    pub full_rescan: bool,
}

fn restore_join_list_cow<T: Clone, const DIRECT: bool>(
    live: &mut JoinList<T, DIRECT>,
    snap_list: &Arc<JoinList<T, DIRECT>>,
    snap_stamp: Option<ListStamp>,
    cache_slot: &mut Option<(usize, ListStamp)>,
    any_changed: &mut bool,
) -> bool {
    let snap_ptr = Arc::as_ptr(snap_list) as usize;
    let live_stamp = live.stamp();
    if snap_stamp == Some(live_stamp)
        || *cache_slot == Some((snap_ptr, live_stamp))
        || (live.is_empty() && snap_list.is_empty())
    {
        *cache_slot = Some((snap_ptr, live_stamp));
        return false;
    }
    live.clone_from(snap_list);
    *cache_slot = Some((snap_ptr, live.stamp()));
    *any_changed = true;
    true
}

pub fn apply_level_snapshot_in_place(
    game: &mut Game<'_>,
    dim: Dim,
    snap: &LevelSnapshot,
    policy: &RollbackPolicy,
    snap_game_time: i64,
    is_scrub: bool,
) -> (f64, f64, f64) {
    let diff = apply_level_snapshot_in_place_opts(
        game,
        dim,
        snap,
        policy,
        snap_game_time,
        is_scrub,
        true,
        true,
    );
    (diff.blocks_ms, diff.containers_ms, diff.entities_ms)
}

pub fn apply_level_snapshot_in_place_opts(
    game: &mut Game<'_>,
    dim: Dim,
    snap: &LevelSnapshot,
    policy: &RollbackPolicy,
    snap_game_time: i64,
    is_scrub: bool,
    write_raids_to_disk: bool,
    full_rescan_hint: bool,
) -> LevelRestoreDiff {
    let mut chunk_state = restore_level_chunks_and_biomes(game, dim, snap, policy, is_scrub, full_rescan_hint);
    let blocks_ms = chunk_state.blocks_ms;
    let (containers_ms, t_entities) = restore_level_be_and_ticks(game, snap, policy, is_scrub, &mut chunk_state);
    let changed_chunks = chunk_state.changed_chunks;
    let removed_chunks = chunk_state.removed_chunks;
    let blocks_changed_count = chunk_state.blocks_changed_count;
    let sections_changed_count = chunk_state.sections_changed_count;
    let scrub_dirty_chunks = chunk_state.scrub_dirty_chunks;
    let full_rescan = chunk_state.full_rescan;
    if policy.world_time {
        game.world.end_clock = snap.end_clock;
    }

    if policy.world_level_rng {
        game.world.random = snap.random.clone();
    }

    if policy.server_world_border {
        game.border = snap.border.clone();
    }

    if policy.server_forced_chunks {
        game.streaming.forced = snap.forced_chunks.clone();
    }

    let mut any_entity_changed = !changed_chunks.is_empty() || !removed_chunks.is_empty();
    let t_ent_only = std::time::Instant::now();
    let live_entities_backup = with_active_api_plan(|p| {
        p.filter(|plan| plan.has_entities)
            .map(|_| LiveEntitiesBackup::capture(game))
    });
    if policy.entities_presence {
        if !game.fangs.list.is_empty() || !snap.fangs.is_empty() {
            game.fangs.list.clone_from(&snap.fangs);
            any_entity_changed = true;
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
            any_entity_changed = true;
        }
        if !game.portals.entities.is_empty() || !snap.portals_entities.is_empty() {
            game.portals.entities = snap.portals_entities.clone();
        }
        bench_add_mobs(snap.mobs.len());
        let mobs_changed = RESTORE_COW_CACHE.with(|cell| {
            let mut map = cell.borrow_mut();
            let cache = map.entry(dim).or_default();
            let mut changed = false;
            let mc = restore_join_list_cow(
                &mut game.mobs,
                &snap.mobs,
                snap.join_stamps[0],
                &mut cache.join_stamps[0],
                &mut changed,
            );
            if policy.dropped_items {
                restore_join_list_cow(
                    &mut game.dropped,
                    &snap.dropped,
                    snap.join_stamps[1],
                    &mut cache.join_stamps[1],
                    &mut changed,
                );
            }
            if policy.experience_orbs {
                restore_join_list_cow(
                    &mut game.orbs,
                    &snap.orbs,
                    snap.join_stamps[2],
                    &mut cache.join_stamps[2],
                    &mut changed,
                );
            }
            restore_join_list_cow(
                &mut game.creatures.projectiles,
                &snap.projectiles,
                snap.join_stamps[3],
                &mut cache.join_stamps[3],
                &mut changed,
            );
            restore_join_list_cow(
                &mut game.boats,
                &snap.boats,
                snap.join_stamps[4],
                &mut cache.join_stamps[4],
                &mut changed,
            );
            restore_join_list_cow(
                &mut game.carts,
                &snap.carts,
                snap.join_stamps[5],
                &mut cache.join_stamps[5],
                &mut changed,
            );
            restore_join_list_cow(
                &mut game.tnts,
                &snap.tnts,
                snap.join_stamps[6],
                &mut cache.join_stamps[6],
                &mut changed,
            );
            restore_join_list_cow(
                &mut game.falling,
                &snap.falling,
                snap.join_stamps[7],
                &mut cache.join_stamps[7],
                &mut changed,
            );
            restore_join_list_cow(
                &mut game.paintings,
                &snap.paintings,
                snap.join_stamps[8],
                &mut cache.join_stamps[8],
                &mut changed,
            );
            restore_join_list_cow(
                &mut game.item_frames,
                &snap.item_frames,
                snap.join_stamps[9],
                &mut cache.join_stamps[9],
                &mut changed,
            );
            restore_join_list_cow(
                &mut game.armor_stands,
                &snap.armor_stands,
                snap.join_stamps[10],
                &mut cache.join_stamps[10],
                &mut changed,
            );
            restore_join_list_cow(
                &mut game.cushions,
                &snap.cushions,
                snap.join_stamps[11],
                &mut cache.join_stamps[11],
                &mut changed,
            );
            restore_join_list_cow(
                &mut game.crystals,
                &snap.crystals,
                snap.join_stamps[12],
                &mut cache.join_stamps[12],
                &mut changed,
            );
            any_entity_changed |= changed;
            mc
        });
        if mobs_changed {
            for m in game.mobs.iter_mut() {
                m.extra.static_env_stamp = None;
                m.needs_sync = true;
                m.sync_position = !is_scrub;
            }
        } else if (!changed_chunks.is_empty() || !removed_chunks.is_empty()) && !game.mobs.is_empty()
        {
            for m in game.mobs.iter_mut() {
                m.extra.static_env_stamp = None;
            }
        }
        if !game.others.is_empty() || !snap.others.is_empty() {
            game.others.clone_from(&snap.others);
            any_entity_changed = true;
        }
        if game.dragon.as_ref().is_some() || snap.dragon.is_some() {
            if let Some(d) = snap.dragon.as_ref().and_then(|d| d.to_live(game.level.seed)) {
                game.dragon.replace(d);
            } else {
                game.dragon.discard();
            }
            any_entity_changed = true;
        }
        if !game.knot_ids.is_empty() || !snap.knot_ids.is_empty() {
            game.knot_ids.clone_from(&snap.knot_ids);
        }
        game.persist = Default::default();
        for (&id, &uuid) in &snap.persist_uuids {
            game.persist.uuids.insert(id, uuid);
        }
        if !snap.persist_raw.is_empty() {
            game.persist.raw.clone_from(&snap.persist_raw);
        }
        if !snap.persist_passenger_slots.is_empty() {
            game.persist
                .passenger_slots
                .clone_from(&snap.persist_passenger_slots);
        }
        if !game.tridents.is_empty() || !snap.tridents.is_empty() {
            game.tridents.clear();
            let registry = game.pack.assets.registry;
            for ts in &snap.tridents {
                if let Some(n) = horizon_client::entity_nbt::trident_from_nbt(&ts.nbt) {
                    let mut t =
                        horizon_gameplay::trident::ThrownTrident::from_nbt(n, &ts.nbt, registry);
                    t.id = ts.id;
                    t.previous = ts.previous;
                    t.in_ground_time = ts.in_ground_time;
                    t.no_physics = ts.no_physics;
                    t.owner = ts.owner;
                    t.guest = ts.guest;
                    game.tridents.push(t);
                    if ts.join.is_joined()
                        && let Some(last) = game.tridents.last_mut()
                    {
                        last.join = ts.join;
                    }
                }
            }
            any_entity_changed = true;
        }
        if !game.rockets.is_empty() || !snap.rockets.is_empty() {
            game.rockets.clear();
            for rs in &snap.rockets {
                if let Some(rn) =
                    horizon_client::entity_nbt::firework_rocket_from_nbt(&rs.nbt, None)
                {
                    let mut r = horizon_gameplay::fireworks::Rocket::from_nbt(rn);
                    r.id = rs.id;
                    r.attached = rs.attached;
                    r.guest = rs.guest;
                    r.owner = rs.owner;
                    r.attached_to = rs.attached_to;
                    game.rockets.push(r);
                }
            }
            any_entity_changed = true;
        }
        game.bolts.clear();
        if !game.breath_clouds.is_empty() || !snap.breath_clouds.is_empty() {
            game.breath_clouds.clear();
            for bs in &snap.breath_clouds {
                if let Some((_, mut cloud)) = super::super::potions::potion_cloud_from_nbt(&bs.nbt)
                {
                    cloud.id = bs.id;
                    cloud.motion = bs.motion;
                    cloud.from_dragon = bs.from_dragon;
                    cloud.victims = bs.victims.clone();
                    game.breath_clouds.push(cloud);
                } else if bs.from_dragon || bs.potion_none {
                    game.breath_clouds.push(super::super::dragon::Breath {
                        attachment_lifetime: Default::default(),
                        join: Default::default(),
                        id: bs.id,
                        at: bs.at,
                        motion: bs.motion,
                        radius: bs.radius,
                        age: bs.age,
                        duration: bs.duration,
                        from_dragon: bs.from_dragon,
                        victims: bs.victims.clone(),
                        potion: None,
                    });
                }
            }
            any_entity_changed = true;
        }
        game.potions.rreturn_restore_thrown(&snap.thrown_potions);
        game.potions.clouds.clear();
    }
    if let Some(ref backup) = live_entities_backup {
        let merged = with_active_api_plan(|p| {
            p.is_some_and(|plan| {
                api_apply_selective_entities(game, dim.id(), snap, backup, plan, is_scrub)
            })
        });
        if merged {
            RESTORE_COW_CACHE.with(|cell| {
                cell.borrow_mut().remove(&dim);
            });
            any_entity_changed = true;
        }
    }

    restore_level_raids(game, dim, snap, policy, write_raids_to_disk);

    if any_entity_changed {
        game.mob_index = Default::default();
        game.dropped_index = Default::default();
        game.falling_index = Default::default();
        game.orb_index = Default::default();
        game.orb_grid = Default::default();
        game.tnt_index = Default::default();
    }
    let t_sculk = std::time::Instant::now();
    let sculk_snap = if policy.blocks && policy.block_entities && policy.entities_presence {
        snap.sculk_runtime.as_deref()
    } else {
        None
    };
    game.rreturn_restore_sculk_for_rollback(sculk_snap, &changed_chunks, &removed_chunks, full_rescan);
    let sculk_ns = t_sculk.elapsed().as_nanos().min(u64::MAX as u128) as u64;
    bench_add_ns(Phase::SculkReset, sculk_ns);
    game.world.loaded_entities.clear();
    game.world.entities_pending.clear();
    game.world.loaded_chunks.clear();
    if is_scrub {
        game.world.modified.clear();
        game.world.modified.extend(
            scrub_dirty_chunks
                .into_iter()
                .filter(|k| game.world.chunks.contains_key(k)),
        );
    } else if write_raids_to_disk || full_rescan {
        game.world.modified.clear();
    } else {
        for &k in &removed_chunks {
            game.world.modified.remove(&k);
        }
        for &k in &changed_chunks {
            game.world.modified.insert(k);
        }
    }
    if policy.blocks {
        game.world.immediate_sections.clear();
        game.world.watched_writes.clear();
        game.world.block_packet_states.clear();
        if let Some(writes) = game.world.path_writes.as_mut() {
            writes.clear();
        }
        if policy.biomes {
            game.world.light_edits = snap.light_edits.clone();
            game.world.light_checks.clear();
            game.world.dirty_light = snap.dirty_light.clone();
            game.world.seam_light = snap.seam_light.clone();
        }
    }
    game.postprocess_ready = Default::default();
    restore_spawn_tracker_history(game, dim, &snap.spawn_tracker_history);
    if (policy.blocks || policy.biomes || policy.block_entities)
        && (!changed_chunks.is_empty() || !removed_chunks.is_empty() || full_rescan)
    {
        game.creaking = Default::default();
        game.structure_templates.clear();
        game.test_highlights.clear();
    }
    if policy.block_entities {
        game.world.chest_openers.clear();
        for &(k, v) in &snap.chest_openers {
            game.world.chest_openers.insert(k, v);
        }
        game.world.shulkers.clear();
    }
    if policy.block_events {
        game.world.moving_piston_fallback.clear();
    }
    let dim_str = dim.id();
    game.world.attachments = with_active_api_plan(|plan_opt| {
        if let Some(plan) = plan_opt {
            api_merge_attachments(
                &game.world.attachments,
                &snap.world_attachments,
                rr_api::AttachmentHolderKind::Level,
                dim_str,
                None,
                None,
                None,
                plan.ext_policy.world_attachments,
                plan,
            )
        } else {
            snap.world_attachments.clone()
        }
    });
    game.world.attachment_syncs.clear();

    if !game.last_hurt_by_player.is_empty() || !snap.last_hurt_by_player.is_empty() {
        game.last_hurt_by_player = snap.last_hurt_by_player.clone();
    }
    if !game.love_cause.is_empty() || !snap.love_cause.is_empty() {
        game.love_cause = snap.love_cause.clone();
    }
    if policy.entities_presence && (!game.died.is_empty() || !snap.died.is_empty()) {
        game.died.clear();
        for &id in &snap.died {
            game.died.insert(id);
        }
    }
    game.combat = Default::default();
    game.guest_combat.clear();
    game.stabbed.clear();
    game.stabbed_projectiles.clear();
    game.player_stabs.clear();
    game.kinetic_feedback.clear();
    game.brushing = Default::default();
    game.persist.piston_deltas = Default::default();
    game.potions.cloud_doses = Default::default();
    if (policy.block_ticks || policy.block_entities)
        && (!game.lectern_pulses.is_empty() || !snap.lectern_pulses.is_empty())
    {
        game.lectern_pulses = snap.lectern_pulses.clone();
    }
    if !game.be_anims.shulkers.is_empty()
        || !game.be_anims.gateway_servers.is_empty()
        || !snap.shulker_anims.is_empty()
        || !snap.gateway_anims.is_empty()
    {
        let be_anim_kinds = std::mem::take(&mut game.be_anims.kinds);
        game.be_anims = Default::default();
        game.be_anims.kinds = be_anim_kinds;
        if game.be_anims.kinds.is_empty() {
            game.be_anims.classify(game.pack.assets.registry);
        }
        if policy.block_entities {
            game.lid_openers = snap.lid_openers.clone();
            for (pos, shulker) in &snap.shulker_anims {
                game.be_anims.shulkers.insert(*pos, shulker.clone());
            }
            for (pos, gw) in &snap.gateway_anims {
                game.be_anims.gateway_servers.insert(*pos, *gw);
            }
            game.sync_shulkers();
        }
    } else if policy.block_entities && (!game.lid_openers.is_empty() || !snap.lid_openers.is_empty())
    {
        game.lid_openers = snap.lid_openers.clone();
    }
    let jukebox_positions: Vec<[i32; 3]> = game
        .jukebox_sounds
        .keys()
        .map(|&(x, y, z)| [x, y, z])
        .collect();
    for pos in jukebox_positions {
        game.jukebox_stop_event(pos);
    }
    game.lan_songs.clear();
    if snap.has_playing_jukebox {
        let playing_jukeboxes: Vec<(i32, i32, i32)> = game
            .world
            .block_entities
            .iter()
            .filter_map(|(&pos, be)| matches!(be, BlockEntity::Jukebox(j) if j.playing).then_some(pos))
            .collect();
        for pos in playing_jukeboxes {
            if let Some(BlockEntity::Jukebox(j)) = game.world.block_entities.get_mut(&pos) {
                j.loaded_clock = false;
                j.ticks = 0;
            }
        }
    }
    game.lan_cushion_breaks.clear();
    game.lan_global_events.clear();
    if !is_scrub
        && let Some(host) = game.lan.as_mut()
    {
        host.states.clear();
        host.idle_states = Default::default();
    }

    game.creatures.wind_source = None;
    game.creatures.late_wind_pushes.clear();
    game.creatures.wind_bursts.clear();
    game.creatures.smash_pushes.clear();
    game.creatures.sweeps.clear();
    game.creatures.ticked.clear();
    game.creatures.deferred_hits = false;
    game.creatures.hook_targets.clear();
    game.creatures.hook_pulls.clear();
    game.creatures.tick_buffer.clear();
    game.creatures.lan_explosions.clear();
    game.creatures.lan_sounds.clear();
    game.creatures.lan_particles.clear();
    game.leash_boats.clear();
    game.spawner_tick_positions.clear();
    game.trial_spawner_tick_positions.clear();
    game.pass_mobs = None;
    game.item_columns = None;
    game.pickup_columns = None;
    game.tnt_refused = None;
    game.mount = Default::default();
    game.posed_rider = game.riding;
    game.use_delay = 0;
    game.forced_hit = None;
    game.tick_hit = None.into();
    game.tick_mob = None;
    game.use_failed = false;

    game.spill = Default::default();
    game.pending = Default::default();
    if !is_scrub {
        game.particles.clear();
        game.particles.sounds.clear();
        game.pickups.clear();
        game.transient_blocks.clear();
        game.destroying.clear();
        game.mining = None;
    }
    game.lan_events.clear();
    game.lan_block_events.clear();
    game.lan_entity_events.clear();
    game.lan_critical_hits.clear();
    game.lan_kinetic_hits.clear();
    game.guest_equipment_breaks.clear();
    game.started_riding.clear();
    game.admin_feedback.clear();
    game.cmds.waypoint_dirty.clear();
    game.set_camera(None);
    game.cmds.guest_cameras.clear();
    game.cmds.camera_requests.clear();
    game.cmds.profile_fetches.clear();
    game.cmds.pregen = None;
    game.streaming.set_band(None);
    game.cmds.waypoints = None;
    game.cmds.waypoint_icons.clear();
    game.mount_menu_reset();
    game.ender_open = None;
    game.close_sign_editor();
    game.close_dialogs();
    game.close_book();
    game.close_mod_screen();
    game.mod_container_viewers.clear();
    game.kept_block_entities.get_mut().clear();
    game.close_container();
    game.station = None;
    game.container = None;
    game.craft_table = None;
    game.sign_edit = None;
    game.book = None;
    game.command_block_screen = None;
    if any_entity_changed {
        game.reset_entity_residency();
    }
    let _ = t_entities;
    let ent_ns = t_ent_only.elapsed().as_nanos().min(u64::MAX as u128) as u64;
    bench_add_ns(Phase::SpawnNbt, ent_ns.saturating_sub(sculk_ns));
    let entities_ms = ent_ns as f64 / 1_000_000.0;
    LevelRestoreDiff {
        blocks_ms,
        containers_ms,
        entities_ms,
        changed_chunks,
        removed_chunks,
        blocks_changed: blocks_changed_count,
        sections_changed: sections_changed_count,
        full_rescan,
    }
}
