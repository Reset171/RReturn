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
    let hot_fast_chunks = !is_scrub && policy.blocks && policy.biomes;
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
                            for (s_idx, target_sec) in target_chunk.sections.iter().enumerate() {
                                if let Some(live_sec) = live_chunk.sections.get(s_idx)
                                    && !Arc::ptr_eq(live_sec, target_sec)
                                    && (live_sec.blocks != target_sec.blocks
                                        || live_sec.biomes != target_sec.biomes
                                        || !live_sec.light.same_as(&target_sec.light))
                                {
                                    sections_changed_count += 1;
                                }
                            }
                            game.world.chunks.insert(key, Arc::clone(target_chunk));
                            changed_chunks.push(key);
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
            let mut to_insert: Vec<((i32, i32), Arc<Chunk>)> = Vec::new();
            for (&k, target_chunk) in snap.chunks.iter() {
                if let Some(live_chunk) = game.world.chunks.get(&k) {
                    if !Arc::ptr_eq(live_chunk, target_chunk) {
                        for (s_idx, target_sec) in target_chunk.sections.iter().enumerate() {
                            if let Some(live_sec) = live_chunk.sections.get(s_idx)
                                && !Arc::ptr_eq(live_sec, target_sec)
                                && (live_sec.blocks != target_sec.blocks
                                    || live_sec.biomes != target_sec.biomes
                                    || !live_sec.light.same_as(&target_sec.light))
                            {
                                sections_changed_count += 1;
                            }
                        }
                        to_insert.push((k, Arc::clone(target_chunk)));
                    }
                } else {
                    sections_changed_count += target_chunk.sections.len();
                    to_insert.push((k, Arc::clone(target_chunk)));
                }
            }
            for (k, arc) in to_insert {
                game.world.chunks.insert(k, arc);
                changed_chunks.push(k);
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
            if game.lan.as_mut().is_some() {
                let biome_chunks = changed_chunks.clone();
                if let Some(host) = game.lan.as_mut() {
                    host.hub.resend_biomes(&game.world, &biome_chunks);
                }
            }
        } else if game.world.inhabited.len() != snap.inhabited.len() {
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
    let t_containers = std::time::Instant::now();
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
    let containers_ms = (std::time::Instant::now() - t_containers).as_secs_f64() * 1000.0;
    let t_entities = std::time::Instant::now();

    if hot_fast_chunks {
        for &key in changed_chunks.iter().chain(removed_chunks.iter()) {
            game.random_tick_sections.remove(&key);
            game.portals.sections.remove(&key);
        }
    } else {
        for &key in old_chunks.keys().chain(game.world.chunks.keys()) {
            game.random_tick_sections.remove(&key);
            game.portals.sections.remove(&key);
        }
    }

    let t_ticks = std::time::Instant::now();
    if policy.block_ticks || policy.fluid_ticks {
        if !is_scrub && !full_rescan && policy.block_ticks && policy.fluid_ticks {
            for &(cx, cz) in &removed_chunks {
                let _ = game.block_ticks.remove_chunk(ChunkPos::new(cx, cz));
            }
            if game.block_ticks.blocks.count() == 0
                && game.block_ticks.fluids.count() == 0
                && snap.chunk_ticks.is_empty()
            {
                for &(cx, cz) in &changed_chunks {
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
    bench_accum(Phase::BlockTicks, t_ticks);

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

    if any_entity_changed {
        game.spawn_scratch = Default::default();
        game.mob_index = Default::default();
    }
    let t_sculk = std::time::Instant::now();
    game.rreturn_reset_sculk_for_rollback(&changed_chunks, &removed_chunks, full_rescan);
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
        if let Some(writes) = game.world.path_writes.as_mut() {
            writes.clear();
        }
        if policy.biomes {
            game.world.light_edits.clear();
            game.world.dirty_light.clear();
        }
    }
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
    game.world.attachments = snap.world_attachments.clone();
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
    game.player_stabs.clear();
    game.kinetic_feedback.clear();
    game.brushing = Default::default();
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
    for (_, sound_id) in std::mem::take(&mut game.jukebox_sounds) {
        game.audio.stop_and_release(sound_id);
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