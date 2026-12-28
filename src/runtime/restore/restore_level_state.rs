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

use super::restore_level_chunks::LevelChunkRestoreState;

pub fn restore_level_be_and_ticks(
    game: &mut Game<'_>,
    snap: &LevelSnapshot,
    policy: &RollbackPolicy,
    is_scrub: bool,
    chunks: &mut LevelChunkRestoreState,
) -> (f64, std::time::Instant) {
    let hot_fast_chunks = chunks.hot_fast_chunks;
    let old_chunks = &chunks.old_chunks;
    let old_be_encoded = &chunks.old_be_encoded;
    let old_block_names = &chunks.old_block_names;
    let changed_chunks = &chunks.changed_chunks;
    let removed_chunks = &chunks.removed_chunks;
    let full_rescan = chunks.full_rescan;
    let scrub_dirty_chunks = &mut chunks.scrub_dirty_chunks;
    let t_containers = std::time::Instant::now();
    let need_selective_be = with_active_api_plan(|p| {
        p.is_some_and(|plan| {
            plan.has_block_entities
                || plan.has_blocks
                || plan.has_attachments
                || !plan.ext_policy.be_attachments
        })
    });
    let live_be_backup = if need_selective_be {
        Some(api_capture_live_be_state(game))
    } else {
        None
    };
    if policy.block_entities {
        let both_bes_empty = !is_scrub
            && game.world.block_entities.is_empty()
            && snap.block_entities.is_empty()
            && snap.be_attachments.is_empty();
        if !both_bes_empty {
            let mut be_positions: HashSet<(i32, i32, i32)> =
                game.world.block_entities.keys().copied().collect();
            be_positions.extend(snap.block_entities.keys().copied());
            game.world.block_entities.clear();
            let mut inserted: HashSet<(i32, i32, i32)> =
                HashSet::with_capacity(snap.block_entities.len());
            for &pos in &snap.block_entity_ticker_order {
                if pos.1 == horizon_gameplay::minecarts::CART_KEY_Y || inserted.contains(&pos) {
                    continue;
                }
                if let Some(be) = snap.block_entities.get(&pos) {
                    game.world
                        .block_entities
                        .load_chunk(vec![(pos, be.clone())]);
                    inserted.insert(pos);
                }
            }
            let mut by_chunk: BTreeMap<(i32, i32), Vec<((i32, i32, i32), BlockEntity)>> =
                BTreeMap::new();
            for (&pos, be) in snap.block_entities.iter() {
                if pos.1 == horizon_gameplay::minecarts::CART_KEY_Y || inserted.contains(&pos) {
                    continue;
                }
                by_chunk
                    .entry((pos.0 >> 4, pos.2 >> 4))
                    .or_default()
                    .push((pos, be.clone()));
            }
            for (_, mut chunk_bes) in by_chunk {
                chunk_bes.sort_unstable_by_key(|(pos, _)| *pos);
                game.world.block_entities.load_chunk(chunk_bes);
            }
            for (pos, att) in &snap.be_attachments {
                game.world
                    .block_entities
                    .restore_attachments(*pos, att.clone());
            }
            if game.world.block_entities.has_states() {
                let _ = game.world.block_entities.tickers(|p| {
                    game.world
                        .chunks
                        .get(&(p.0 >> 4, p.2 >> 4))
                        .map_or(0, |c| c.block(p.0 & 15, p.1, p.2 & 15).0)
                });
            }
            for &pos in &snap.block_entity_asleep {
                if game.world.block_entities.contains_key(&pos) {
                    game.world.block_entities.sleep(pos);
                }
            }
            if is_scrub {
                let facts = game.res.facts();
                for &pos in &be_positions {
                    let new_encoded = game.world.block_entities.get(&pos).map(|be| {
                        let block_name = &facts.get(game.world.block(pos.0, pos.1, pos.2)).name;
                        block_entity_encode::encode(pos, be, block_name.as_ref())
                    });
                    if old_be_encoded.get(&pos) != new_encoded.as_ref() {
                        scrub_dirty_chunks.insert((pos.0 >> 4, pos.2 >> 4));
                    }
                }
                for pos in old_block_names.keys().chain(snap.block_names.keys()) {
                    if old_block_names.get(pos) != snap.block_names.get(pos) {
                        scrub_dirty_chunks.insert((pos.0 >> 4, pos.2 >> 4));
                    }
                }
            }
            if let Some(log) = game.world.block_log.as_mut() {
                for pos in be_positions {
                    log.push(pos);
                }
            }
        }
        if !game.world.block_names.is_empty() || !snap.block_names.is_empty() {
            game.world.block_names = (*snap.block_names).clone();
        }
        if !game.hoppers.is_empty() || !snap.hoppers.is_empty() {
            game.hoppers = snap.hoppers.clone();
        }
        bench_accum(Phase::ChunkBeLoad, t_containers);
    }
    if let Some((ref live_bes, ref live_be_att)) = live_be_backup {
        let dim_str = game.dim.id().to_owned();
        with_active_api_plan(|p| {
            if let Some(plan) = p {
                api_apply_selective_block_entities(
                    game,
                    &dim_str,
                    snap,
                    live_bes,
                    live_be_att,
                    plan,
                    is_scrub,
                    scrub_dirty_chunks,
                );
            }
        });
    }
    let containers_ms = (std::time::Instant::now() - t_containers).as_secs_f64() * 1000.0;
    let t_entities = std::time::Instant::now();

    if hot_fast_chunks {
        for &key in changed_chunks.iter().chain(removed_chunks.iter()) {
            game.random_tick_sections.remove(&key);
            game.portals.sections.remove(&key);
            game.portals.travel_sections.remove(&key);
        }
    } else {
        for &key in old_chunks.keys().chain(game.world.chunks.keys()) {
            game.random_tick_sections.remove(&key);
            game.portals.sections.remove(&key);
            game.portals.travel_sections.remove(&key);
        }
    }

    let t_ticks = std::time::Instant::now();
    let selective_live_ticks = with_active_api_plan(|p| {
        p.filter(|plan| plan.has_block_tick_rules())
            .map(|plan| api_capture_live_chunk_ticks(game, game.dim.id(), plan))
    });
    if policy.block_ticks || policy.fluid_ticks {
        if !is_scrub && !full_rescan && policy.block_ticks && policy.fluid_ticks {
            for &(cx, cz) in removed_chunks {
                let _ = game.block_ticks.remove_chunk(ChunkPos::new(cx, cz));
            }
            if game.block_ticks.blocks.count() == 0
                && game.block_ticks.fluids.count() == 0
                && snap.chunk_ticks.is_empty()
            {
                for &(cx, cz) in changed_chunks {
                    let cpos = ChunkPos::new(cx, cz);
                    if game.block_ticks.blocks.chunk(cpos).is_none() {
                        let _ = game.block_ticks.add_chunk(
                            cpos,
                            ChunkTicks::default(),
                            ChunkTicks::default(),
                        );
                    }
                }
                if (!removed_chunks.is_empty() || !changed_chunks.is_empty())
                    && game.tick_chunks.synchronize(&game.world.chunks)
                {
                    let added = game.tick_chunks.take_added();
                    game.tick_chunks.recycle_added(added);
                }
                if !removed_chunks.is_empty() || !changed_chunks.is_empty() {
                    game.update_chunk_tickets();
                }
            } else {
                game.block_ticks.blocks = Default::default();
                game.block_ticks.fluids = Default::default();
                game.tick_chunks.clear();
                if game.tick_chunks.synchronize(&game.world.chunks) {
                    let added = game.tick_chunks.take_added();
                    game.tick_chunks.recycle_added(added);
                }
                let mut snap_chunk_keys: Vec<(i32, i32)> =
                    game.world.chunks.keys().copied().collect();
                snap_chunk_keys.sort_unstable();
                for (cx, cz) in snap_chunk_keys {
                    let cpos = ChunkPos::new(cx, cz);
                    let (b_to_add, f_to_add) = snap
                        .chunk_ticks
                        .get(&(cx, cz))
                        .cloned()
                        .unwrap_or_default();
                    let has_pending = b_to_add.count() > b_to_add.queued().len()
                        || f_to_add.count() > f_to_add.queued().len();
                    if game.block_ticks.add_chunk(cpos, b_to_add, f_to_add).is_ok()
                        && has_pending
                    {
                        game.tick_chunks.wait((cx, cz));
                    }
                }
                game.update_chunk_tickets();
            }
        } else {
            let mut old_ticks = FxHashMap::default();
            if !policy.block_ticks || !policy.fluid_ticks || is_scrub {
                for &(cx, cz) in old_chunks.keys() {
                    let (old_b, old_f) = game.block_ticks.remove_chunk(ChunkPos::new(cx, cz));
                    old_ticks.insert(
                        (cx, cz),
                        (old_b.unwrap_or_default(), old_f.unwrap_or_default()),
                    );
                }
            }
            game.block_ticks.blocks = Default::default();
            game.block_ticks.fluids = Default::default();
            game.tick_chunks.clear();
            if game.tick_chunks.synchronize(&game.world.chunks) {
                let added = game.tick_chunks.take_added();
                game.tick_chunks.recycle_added(added);
            }

            let mut snap_chunk_keys: Vec<(i32, i32)> = game.world.chunks.keys().copied().collect();
            snap_chunk_keys.sort_unstable();
            for (cx, cz) in snap_chunk_keys {
                let cpos = ChunkPos::new(cx, cz);
                let (old_b, old_f) = old_ticks.remove(&(cx, cz)).unwrap_or_default();
                let (snap_b, snap_f) = snap
                    .chunk_ticks
                    .get(&(cx, cz))
                    .cloned()
                    .unwrap_or_default();
                let b_to_add = if policy.block_ticks { snap_b } else { old_b.clone() };
                let f_to_add = if policy.fluid_ticks { snap_f } else { old_f.clone() };
                if is_scrub
                    && (!chunk_ticks_eq(Some(&old_b), &b_to_add)
                        || !chunk_ticks_eq(Some(&old_f), &f_to_add))
                {
                    scrub_dirty_chunks.insert((cx, cz));
                }
                let has_pending = b_to_add.count() > b_to_add.queued().len()
                    || f_to_add.count() > f_to_add.queued().len();
                if game.block_ticks.add_chunk(cpos, b_to_add, f_to_add).is_ok() && has_pending {
                    game.tick_chunks.wait((cx, cz));
                }
            }
            game.update_chunk_tickets();
        }
        game.block_ticks.random_tick_value = snap.random_tick_value;
        if !game.block_ticks.comparator_outputs.is_empty() || !snap.comparator_outputs.is_empty() {
            game.block_ticks.comparator_outputs = snap.comparator_outputs.clone();
        }
        if !game.block_ticks.torch_toggles.is_empty() || !snap.torch_toggles.is_empty() {
            game.block_ticks.torch_toggles = snap.torch_toggles.clone();
        }
    } else {
        if game.tick_chunks.synchronize(&game.world.chunks) {
            let added = game.tick_chunks.take_added();
            game.tick_chunks.recycle_added(added);
        }
        game.update_chunk_tickets();
        game.start_ticking_chunks();
    }

    if policy.block_events {
        if !game.block_ticks.moving_pistons.is_empty() || !snap.moving_pistons.is_empty() {
            game.block_ticks.moving_pistons.clear();
            for &(pos, piston) in &snap.moving_pistons {
                game.block_ticks.load_moving_piston(pos, piston);
            }
            game.world.moving_pistons = snap
                .moving_pistons
                .iter()
                .map(|&(pos, piston)| ([pos.x, pos.y, pos.z], piston.shape_state()))
                .collect();
        }
        if !game.block_ticks.piston_pushes.is_empty() || !snap.piston_pushes.is_empty() {
            game.block_ticks.piston_pushes = snap.piston_pushes.clone();
        }
        if !snap.block_events.is_empty() {
            game.block_ticks.retain_block_events(|_| false);
            for &ev in &snap.block_events {
                game.block_ticks.queue_block_event(ev);
            }
        } else {
            game.block_ticks.retain_block_events(|_| false);
        }
    }
    if let Some(ref live_ticks) = selective_live_ticks {
        let dim_str = game.dim.id().to_owned();
        with_active_api_plan(|p| {
            if let Some(plan) = p {
                api_apply_selective_chunk_ticks(
                    game,
                    &dim_str,
                    live_ticks,
                    plan,
                    is_scrub,
                    scrub_dirty_chunks,
                );
            }
        });
    }
    bench_accum(Phase::BlockTicks, t_ticks);

    (containers_ms, t_entities)
}

pub fn restore_level_raids(
    game: &mut Game<'_>,
    dim: Dim,
    snap: &LevelSnapshot,
    policy: &RollbackPolicy,
    write_raids_to_disk: bool,
) {
    if policy.world_raids {
        if let Some(raids) = &snap.raids_mem {
            game.raiding.raids = raids.clone();
            if snap.raid_runtime.present {
                game.rreturn_restore_raid_runtime(dim, &snap.raid_runtime);
            }
            if write_raids_to_disk
                && let Some(bytes) = &snap.raids_dat
            {
                let path = raids_dat_path(&game.world_root, dim);
                if let Some(parent) = path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(&path, bytes);
            }
        } else {
            let path = raids_dat_path(&game.world_root, dim);
            match &snap.raids_dat {
                Some(bytes) => {
                    if let Some(parent) = path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let _ = fs::write(&path, bytes);
                }
                None => {
                    let _ = fs::remove_file(&path);
                }
            }
            if snap.raid_runtime.present && !snap.raid_runtime.loaded {
                game.rreturn_clear_raid_runtime();
                game.rreturn_restore_raid_runtime(dim, &snap.raid_runtime);
            } else {
                let saved_det_rng = det_rng_raw_state();
                game.raiding.loaded = None;
                if snap.raid_runtime.present && snap.raid_runtime.unseeded.is_some() {
                    game.rreturn_read_raids_only();
                } else {
                    game.load_raids();
                }
                restore_det_rng_raw(saved_det_rng.0, saved_det_rng.1);
                if snap.raid_runtime.present {
                    game.rreturn_restore_raid_runtime_after_disk_load(&snap.raid_runtime);
                }
            }
        }
    }
}
