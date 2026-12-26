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


pub struct LevelChunkRestoreState {
    pub hot_fast_chunks: bool,
    pub old_chunks: FxHashMap<(i32, i32), Arc<Chunk>>,
    pub scrub_dirty_chunks: HashSet<(i32, i32)>,
    pub old_be_encoded: HashMap<(i32, i32, i32), Tag>,
    pub old_block_names: FxHashMap<(i32, i32, i32), Tag>,
    pub changed_chunks: Vec<(i32, i32)>,
    pub removed_chunks: Vec<(i32, i32)>,
    pub blocks_changed_count: usize,
    pub sections_changed_count: usize,
    pub full_rescan: bool,
    pub blocks_ms: f64,
}

pub fn restore_level_chunks_and_biomes(
    game: &mut Game<'_>,
    dim: Dim,
    snap: &LevelSnapshot,
    policy: &RollbackPolicy,
    is_scrub: bool,
    full_rescan_hint: bool,
) -> LevelChunkRestoreState {
    let hot_fast_chunks = !is_scrub && policy.blocks && policy.biomes;
    let selective_live_chunks = with_active_api_plan(|p| {
        p.filter(|plan| plan.needs_selective_chunk_blocks())
            .map(|plan| api_capture_live_chunks_for_rules(game, dim.id(), plan))
    });
    let old_chunks: FxHashMap<(i32, i32), Arc<Chunk>> = if !hot_fast_chunks {
        (&*game.world.chunks).clone()
    } else {
        FxHashMap::default()
    };
    let mut scrub_dirty_chunks: HashSet<(i32, i32)> = if is_scrub {
        game.world.modified.iter().copied().collect()
    } else {
        HashSet::new()
    };
    let old_inhabited: FxHashMap<(i32, i32), i64> = if is_scrub {
        game.world.inhabited.clone()
    } else {
        Default::default()
    };
    let old_be_encoded: HashMap<(i32, i32, i32), Tag> = if is_scrub && policy.block_entities {
        let facts = game.res.facts();
        game.world
            .block_entities
            .iter()
            .map(|(&pos, be)| {
                let block_name = &facts.get(game.world.block(pos.0, pos.1, pos.2)).name;
                (pos, block_entity_encode::encode(pos, be, block_name.as_ref()))
            })
            .collect()
    } else {
        HashMap::new()
    };
    let old_block_names: FxHashMap<(i32, i32, i32), Tag> = if is_scrub && policy.block_entities {
        game.world.block_names.clone()
    } else {
        Default::default()
    };

    let mut changed_chunks: Vec<(i32, i32)> = Vec::new();
    let mut biome_changed_chunks: Vec<(i32, i32)> = Vec::new();
    let mut removed_chunks: Vec<(i32, i32)> = Vec::new();
    let mut blocks_changed_count = 0usize;
    let mut sections_changed_count = 0usize;
    let full_rescan = is_scrub || !hot_fast_chunks || full_rescan_hint;

    let t_blocks = std::time::Instant::now();
    if hot_fast_chunks {
        bench_add_chunks(snap.chunks.len());
        let snap_ptr = Arc::as_ptr(&snap.chunks) as usize;
        let cursor = RESTORE_COW_CACHE
            .with(|c| {
                c.borrow().get(&dim).and_then(|e| {
                    (e.last_snap_chunks_ptr == snap_ptr)
                        .then_some(e.chunk_cursor)
                        .flatten()
                })
            })
            .or(snap.chunks_touch_cursor);

        let mut used_cursor = false;
        if let Some(cur) = cursor
            && game.world.chunks.len() == snap.chunks.len()
            && let Some(mut candidates) = game
                .world
                .chunks
                .touched_since(cur)
                .map(|iter| iter.copied().collect::<Vec<_>>())
        {
            candidates.sort_unstable();
            candidates.dedup();
            for key in candidates {
                match (game.world.chunks.get(&key).cloned(), snap.chunks.get(&key)) {
                    (Some(live_chunk), Some(target_chunk)) => {
                        if !Arc::ptr_eq(&live_chunk, target_chunk) {
                            let mut biome_diff = false;
                            for (s_idx, target_sec) in target_chunk.sections.iter().enumerate() {
                                if let Some(live_sec) = live_chunk.sections.get(s_idx) {
                                    if !Arc::ptr_eq(live_sec, target_sec) {
                                        let b_diff = live_sec.biomes != target_sec.biomes;
                                        if b_diff {
                                            biome_diff = true;
                                        }
                                        if b_diff
                                            || live_sec.blocks != target_sec.blocks
                                            || !live_sec.light.same_as(&target_sec.light)
                                        {
                                            sections_changed_count += 1;
                                        }
                                    }
                                } else {
                                    sections_changed_count += 1;
                                    biome_diff = true;
                                }
                            }
                            game.world.chunks.insert(key, Arc::clone(target_chunk));
                            changed_chunks.push(key);
                            if biome_diff {
                                biome_changed_chunks.push(key);
                            }
                        }
                    }
                    (Some(_), None) => {
                        game.world.chunks.remove(&key);
                        removed_chunks.push(key);
                    }
                    (None, Some(target_chunk)) => {
                        sections_changed_count += target_chunk.sections.len();
                        game.world.chunks.insert(key, Arc::clone(target_chunk));
                        changed_chunks.push(key);
                        biome_changed_chunks.push(key);
                    }
                    (None, None) => {}
                }
            }
            if game.world.chunks.len() == snap.chunks.len() {
                used_cursor = true;
            }
        }

        if !used_cursor {
            let to_remove: Vec<(i32, i32)> = game
                .world
                .chunks
                .keys()
                .copied()
                .filter(|k| !snap.chunks.contains_key(k))
                .collect();
            for k in to_remove {
                game.world.chunks.remove(&k);
                removed_chunks.push(k);
            }
            let mut to_insert: Vec<((i32, i32), Arc<Chunk>, bool)> = Vec::new();
            for (&k, target_chunk) in snap.chunks.iter() {
                if let Some(live_chunk) = game.world.chunks.get(&k) {
                    if !Arc::ptr_eq(live_chunk, target_chunk) {
                        let mut biome_diff = false;
                        for (s_idx, target_sec) in target_chunk.sections.iter().enumerate() {
                            if let Some(live_sec) = live_chunk.sections.get(s_idx) {
                                if !Arc::ptr_eq(live_sec, target_sec) {
                                    let b_diff = live_sec.biomes != target_sec.biomes;
                                    if b_diff {
                                        biome_diff = true;
                                    }
                                    if b_diff
                                        || live_sec.blocks != target_sec.blocks
                                        || !live_sec.light.same_as(&target_sec.light)
                                    {
                                        sections_changed_count += 1;
                                    }
                                }
                            } else {
                                sections_changed_count += 1;
                                biome_diff = true;
                            }
                        }
                        to_insert.push((k, Arc::clone(target_chunk), biome_diff));
                    }
                } else {
                    sections_changed_count += target_chunk.sections.len();
                    to_insert.push((k, Arc::clone(target_chunk), true));
                }
            }
            for (k, arc, biome_diff) in to_insert {
                game.world.chunks.insert(k, arc);
                changed_chunks.push(k);
                if biome_diff {
                    biome_changed_chunks.push(k);
                }
            }
            if !game.world.chunks.keys().eq(snap.chunks.keys()) {
                let ordered: Vec<((i32, i32), Arc<Chunk>)> = snap
                    .chunks
                    .iter()
                    .map(|(&k, c)| (k, Arc::clone(c)))
                    .collect();
                game.world.chunks.clear();
                for (k, c) in ordered {
                    game.world.chunks.insert(k, c);
                }
            }
        }

        if !changed_chunks.is_empty() || !removed_chunks.is_empty() {
            game.world.revision = game.world.revision.wrapping_add(1);
            game.world.block_log_held.clear();
            let is_solo = game.lan.as_ref().is_none_or(|h| h.hub.guests.len() <= 1);
            if is_solo {
                if let Some(log) = game.world.block_log.as_mut() {
                    log.clear();
                }
                game.world.bulk_log.clear();
                if let Some(log) = game.world.light_log.as_mut() {
                    log.clear();
                }
            } else {
                for &key in &changed_chunks {
                    game.world.bulk_log.insert(key);
                }
            }
            game.world.inhabited = (*snap.inhabited).clone();
            if !biome_changed_chunks.is_empty()
                && let Some(host) = game.lan.as_mut()
            {
                host.hub.resend_biomes(&game.world, &biome_changed_chunks);
            }
        } else if game.world.inhabited != *snap.inhabited {
            game.world.inhabited = (*snap.inhabited).clone();
        }

        let new_cursor = game.world.chunks.touch_cursor();
        RESTORE_COW_CACHE.with(|c| {
            let mut m = c.borrow_mut();
            let entry = m.entry(dim).or_default();
            entry.last_snap_chunks_ptr = snap_ptr;
            entry.chunk_cursor = Some(new_cursor);
        });
        CAPTURE_COW_CACHE.with(|c| {
            let mut m = c.borrow_mut();
            let entry = m.entry(dim).or_default();
            entry.chunks = Some(Arc::clone(&snap.chunks));
            entry.chunk_cursor = Some(new_cursor);
        });
        bench_accum(Phase::ChunkBlocks, t_blocks);
    } else if policy.blocks || policy.biomes {
        let mut changed_coords = Vec::new();
        let mut biome_changed_chunks = Vec::new();

        if !is_scrub {
            for (&(cx, cz), snap_chunk) in snap.chunks.iter() {
                if let Some(live_chunk) = old_chunks.get(&(cx, cz)) {
                    if Arc::ptr_eq(live_chunk, snap_chunk) {
                        continue;
                    }
                    let mut chunk_biome_changed = false;
                    let min_y = snap_chunk.min_y();
                    for (s_idx, snap_sec) in snap_chunk.sections.iter().enumerate() {
                        let Some(live_sec) = live_chunk.sections.get(s_idx) else {
                            continue;
                        };
                        if Arc::ptr_eq(live_sec, snap_sec) {
                            continue;
                        }
                        if policy.biomes && snap_sec.biomes != live_sec.biomes {
                            chunk_biome_changed = true;
                        }
                        if !policy.blocks {
                            continue;
                        }
                        if let (Some(u1), Some(u2)) =
                            (snap_sec.blocks.uniform(), live_sec.blocks.uniform())
                            && u1 == u2
                        {
                            continue;
                        }
                        if snap_sec.blocks == live_sec.blocks {
                            continue;
                        }

                        let y_base = min_y + (s_idx as i32) * 16;
                        let x_base = cx * 16;
                        let z_base = cz * 16;
                        for sy in 0..16 {
                            for sz in 0..16 {
                                for sx in 0..16 {
                                    let idx = ((sy << 8) | (sz << 4) | sx) as usize;
                                    let want = snap_sec.get(idx);
                                    if live_sec.get(idx) != want {
                                        changed_coords.push((
                                            x_base + sx,
                                            y_base + sy,
                                            z_base + sz,
                                            want,
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    if chunk_biome_changed {
                        biome_changed_chunks.push((cx, cz));
                    }
                }
            }
            for (&(cx, cz), live_chunk) in old_chunks.iter() {
                if !snap.chunks.contains_key(&(cx, cz)) {
                    if let Some(disk_chunk) =
                        game.save.load(cx, cz, game.pack.assets.registry, game.res.biomes())
                    {
                        let mut chunk_biome_changed = false;
                        let min_y = disk_chunk.min_y();
                        for (s_idx, disk_sec) in disk_chunk.sections.iter().enumerate() {
                            let Some(live_sec) = live_chunk.sections.get(s_idx) else {
                                continue;
                            };
                            if policy.biomes && disk_sec.biomes != live_sec.biomes {
                                chunk_biome_changed = true;
                            }
                            if !policy.blocks {
                                continue;
                            }
                            if disk_sec.blocks == live_sec.blocks {
                                continue;
                            }
                            let y_base = min_y + (s_idx as i32) * 16;
                            let x_base = cx * 16;
                            let z_base = cz * 16;
                            for sy in 0..16 {
                                for sz in 0..16 {
                                    for sx in 0..16 {
                                        let idx = ((sy << 8) | (sz << 4) | sx) as usize;
                                        let want = disk_sec.get(idx);
                                        if live_sec.get(idx) != want {
                                            changed_coords.push((
                                                x_base + sx,
                                                y_base + sy,
                                                z_base + sz,
                                                want,
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                        if chunk_biome_changed {
                            biome_changed_chunks.push((cx, cz));
                        }
                    }
                }
            }
        }

        bench_add_chunks(snap.chunks.len());
        blocks_changed_count = changed_coords.len();
        bench_add_blocks_changed(blocks_changed_count);

        if !is_scrub && policy.blocks {
            game.world.block_log_held.clear();
            for (wx, wy, wz, want) in changed_coords {
                let _ = game.world.set(wx, wy, wz, BlockStateId(want));
            }
        } else if is_scrub
            && policy.blocks
            && game.lan.as_ref().is_none_or(|h| h.hub.guests.len() <= 1)
        {
            game.world.block_log_held.clear();
            if let Some(log) = game.world.block_log.as_mut() {
                log.clear();
            }
            game.world.bulk_log.clear();
            if let Some(log) = game.world.light_log.as_mut() {
                log.clear();
            }
        }
        bench_accum(Phase::ChunkBlocks, t_blocks);

        if policy.blocks && policy.biomes {
            game.world.chunks = Default::default();
            for (&k, v) in snap.chunks.iter() {
                game.world.chunks.insert(k, v.clone());
            }
            game.world.inhabited = (*snap.inhabited).clone();
            if is_scrub {
                for (&k, live_chunk) in game.world.chunks.iter() {
                    if old_chunks.get(&k).is_none_or(|old| !Arc::ptr_eq(old, live_chunk))
                        || snap.inhabited.get(&k) != old_inhabited.get(&k)
                    {
                        scrub_dirty_chunks.insert(k);
                    }
                }
            }
        } else {
            game.world.chunks = Default::default();
            for (&(cx, cz), snap_chunk) in snap.chunks.iter() {
                if let Some(live_chunk) = old_chunks.get(&(cx, cz)) {
                    let mut chunk_changed = false;
                    let mut c = (**live_chunk).clone();
                    for (s_idx, snap_sec) in snap_chunk.sections.iter().enumerate() {
                        if let Some(sec_arc) = c.sections.get_mut(s_idx) {
                            if (policy.blocks && sec_arc.blocks != snap_sec.blocks)
                                || (policy.biomes && sec_arc.biomes != snap_sec.biomes)
                            {
                                chunk_changed = true;
                            }
                            let sec = Arc::make_mut(sec_arc);
                            if policy.blocks {
                                sec.blocks = snap_sec.blocks.clone();
                            }
                            if policy.biomes {
                                sec.biomes = snap_sec.biomes.clone();
                            }
                        }
                    }
                    if chunk_changed {
                        changed_chunks.push((cx, cz));
                        if is_scrub {
                            scrub_dirty_chunks.insert((cx, cz));
                        }
                        game.world.chunks.insert((cx, cz), Arc::new(c));
                    } else {
                        game.world.chunks.insert((cx, cz), live_chunk.clone());
                    }
                } else {
                    changed_chunks.push((cx, cz));
                    if is_scrub {
                        scrub_dirty_chunks.insert((cx, cz));
                    }
                    game.world.chunks.insert((cx, cz), snap_chunk.clone());
                }
            }
            if is_scrub {
                for &k in game.world.chunks.keys() {
                    if snap.inhabited.get(&k) != old_inhabited.get(&k) {
                        scrub_dirty_chunks.insert(k);
                    }
                }
            }
        }
        if policy.biomes
            && !biome_changed_chunks.is_empty()
            && let Some(host) = game.lan.as_mut()
        {
            host.hub.resend_biomes(&game.world, &biome_changed_chunks);
        }
    }

    let blocks_ms = (std::time::Instant::now() - t_blocks).as_secs_f64() * 1000.0;

    let mut out_state = LevelChunkRestoreState {
        hot_fast_chunks,
        old_chunks,
        scrub_dirty_chunks,
        old_be_encoded,
        old_block_names,
        changed_chunks,
        removed_chunks,
        blocks_changed_count,
        sections_changed_count,
        full_rescan,
        blocks_ms,
    };
    if let Some(ref live_map) = selective_live_chunks {
        with_active_api_plan(|p| {
            if let Some(plan) = p {
                api_apply_selective_blocks(
                    game,
                    dim.id(),
                    live_map,
                    plan,
                    is_scrub,
                    &mut out_state,
                );
            }
        });
        out_state.full_rescan = true;
        RESTORE_COW_CACHE.with(|c| {
            c.borrow_mut().remove(&dim);
        });
        CAPTURE_COW_CACHE.with(|c| {
            c.borrow_mut().remove(&dim);
        });
    }
    out_state
}
