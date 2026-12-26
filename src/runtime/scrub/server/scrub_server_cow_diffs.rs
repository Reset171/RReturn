use super::super::{Dim, Game};
use super::capture::capture_guests_snapshot;
use super::scrub_perf::*;
use super::scrub_server_types::*;
use super::snapshots::*;
use super::types::*;
use horizon_client::{
    chunk::Chunk,
    command_storage::CommandStorage,
    containers::BlockEntity,
    fast_hash::FxHashMap,
    gamerules::GameRules,
    items::ItemStack,
    raid::Raids,
    save::block_entity_encode,
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    world::{HealthRules, Weather},
    worldborder::WorldBorder,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::{BlockPos, ChunkPos},
    random::LevelRandom,
    ticks::ChunkTicks,
};
use horizon_mod_runtime::attachments::Attachments;
use horizon_world::level::{BlockEventData, MovingPiston, Ticks};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, OnceLock},
};


use super::scrub_server_cow::*;

pub fn diff_chunks_via_touch(
    world: &horizon_client::world::World,
    prev: &mut CowLevelPrev,
    force_full: bool,
) -> Vec<((i32, i32), Option<Arc<Chunk>>)> {
    let mut changes = Vec::new();
    let touched_opt: Option<Vec<(i32, i32)>> = prev
        .chunk_touch_cursor
        .and_then(|c| world.chunks.touched_since(c).map(|it| it.copied().collect()));
    if let Some(keys) = touched_opt {
        let mut seen = HashSet::with_capacity(keys.len());
        for pos in keys {
            if !seen.insert(pos) {
                continue;
            }
            match world.chunks.get(&pos) {
                Some(live_chunk) => {
                    let same = prev.chunks.get(&pos).is_some_and(|p| Arc::ptr_eq(p, live_chunk));
                    if !same {
                        let c = Arc::clone(live_chunk);
                        prev.chunks.insert(pos, Arc::clone(&c));
                        prev.chunks_dirty_since_hdr = true;
                        if !force_full {
                            changes.push((pos, Some(c)));
                        }
                    }
                }
                None => {
                    if prev.chunks.remove(&pos).is_some() {
                        prev.chunks_dirty_since_hdr = true;
                        if !force_full {
                            changes.push((pos, None));
                        }
                    }
                }
            }
        }
    } else {
        for (&pos, live_chunk) in world.chunks.iter() {
            let same = prev.chunks.get(&pos).is_some_and(|p| Arc::ptr_eq(p, live_chunk));
            if !same {
                let c = Arc::clone(live_chunk);
                prev.chunks.insert(pos, Arc::clone(&c));
                prev.chunks_dirty_since_hdr = true;
                if !force_full {
                    changes.push((pos, Some(c)));
                }
            }
        }
        let mut removed = Vec::new();
        for &pos in prev.chunks.keys() {
            if !world.chunks.contains_key(&pos) {
                removed.push(pos);
            }
        }
        for pos in removed {
            prev.chunks.remove(&pos);
            prev.chunks_dirty_since_hdr = true;
            if !force_full {
                changes.push((pos, None));
            }
        }
    }
    prev.chunk_touch_cursor = Some(world.chunks.touch_cursor());
    changes
}

pub fn diff_chunk_ticks_cow(
    live_chunks: &FxHashMap<(i32, i32), Arc<Chunk>>,
    block_ticks: &Ticks,
    prev: &mut CowLevelPrev,
    force_full: bool,
) -> Vec<((i32, i32), Option<Arc<(ChunkTicks, ChunkTicks)>>)> {
    let mut changes = Vec::new();
    for &(cx, cz) in live_chunks.keys() {
        let cpos = ChunkPos::new(cx, cz);
        let b = block_ticks.blocks.chunk(cpos);
        let f = block_ticks.fluids.chunk(cpos);
        let non_empty =
            b.is_some_and(|t| t.count() > 0) || f.is_some_and(|t| t.count() > 0);
        if non_empty {
            let unchanged = prev
                .chunk_ticks
                .get(&(cx, cz))
                .is_some_and(|p| chunk_ticks_eq(b, &p.0) && chunk_ticks_eq(f, &p.1));
            if !unchanged {
                let arc = Arc::new((
                    b.cloned().unwrap_or_default(),
                    f.cloned().unwrap_or_default(),
                ));
                prev.chunk_ticks.insert((cx, cz), Arc::clone(&arc));
                prev.ticks_dirty_since_hdr = true;
                if !force_full {
                    changes.push(((cx, cz), Some(arc)));
                }
            }
        } else if prev.chunk_ticks.remove(&(cx, cz)).is_some() {
            prev.ticks_dirty_since_hdr = true;
            if !force_full {
                changes.push(((cx, cz), None));
            }
        }
    }
    let mut unloaded_keys = Vec::new();
    for &k in prev.chunk_ticks.keys() {
        if !live_chunks.contains_key(&k) {
            unloaded_keys.push(k);
        }
    }
    for k in unloaded_keys {
        prev.chunk_ticks.remove(&k);
        prev.ticks_dirty_since_hdr = true;
        if !force_full {
            changes.push((k, None));
        }
    }
    changes
}

pub fn diff_mobs_cow(
    live_mobs: &horizon_client::join_seq::JoinList<super::super::Mob>,
    prev_mobs: &mut FxHashMap<u32, Arc<super::super::Mob>>,
    prev_order: &mut Vec<u32>,
    force_full: bool,
) -> (Vec<(u32, Option<Arc<super::super::Mob>>)>, Option<Arc<Vec<u32>>>) {
    let mut changes = Vec::new();
    let mut new_order = Vec::with_capacity(live_mobs.len());
    let mut seen = HashSet::with_capacity(live_mobs.len());
    for m in live_mobs.iter() {
        seen.insert(m.id);
        new_order.push(m.id);
        let unchanged = prev_mobs.get(&m.id).is_some_and(|p| mob_unchanged(m, p));
        if !unchanged {
            let arc = Arc::new(m.clone());
            prev_mobs.insert(m.id, Arc::clone(&arc));
            if !force_full {
                changes.push((m.id, Some(arc)));
            }
        }
    }
    let mut removed_ids = Vec::new();
    for &id in prev_mobs.keys() {
        if !seen.contains(&id) {
            removed_ids.push(id);
        }
    }
    for id in removed_ids {
        prev_mobs.remove(&id);
        if !force_full {
            changes.push((id, None));
        }
    }
    let order_changed = if !force_full && *prev_order != new_order {
        *prev_order = new_order;
        Some(Arc::new(prev_order.clone()))
    } else {
        if *prev_order != new_order {
            *prev_order = new_order;
        }
        None
    };
    (changes, order_changed)
}

pub fn diff_block_entities_native_cow(
    game: &Game<'_>,
    world: &horizon_client::world::World,
    hoppers: &FxHashMap<(i32, i32, i32), super::super::machines::HopperState>,
    lid_openers: &HashMap<(i32, i32, i32), i32>,
    chunk_changes: &[((i32, i32), Option<Arc<Chunk>>)],
    player_chunks: &[(i32, i32)],
    any_menu_open: bool,
    is_active_dim: bool,
    prev: &mut CowLevelPrev,
    force_full: bool,
) -> (
    Vec<((i32, i32, i32), Option<Arc<BlockEntity>>)>,
    Arc<Vec<(i32, i32, i32)>>,
) {
    let mut changes = Vec::new();

    if prev.block_entities.is_empty() && !world.block_entities.is_empty() {
        prev.beehive_ticks_delta.clear();
        prev.beehive_ticking = None;
        for (&pos, be) in world.block_entities.iter() {
            let arc = Arc::new(be.clone());
            prev.block_entities.insert(pos, Arc::clone(&arc));
            prev.be_dirty_since_hdr = true;
            if !force_full {
                changes.push((pos, Some(arc)));
            }
        }
        return (changes, empty_beehive_ticking());
    }

    let mut candidates: HashSet<(i32, i32, i32)> = HashSet::new();

    if prev.block_entities.len() != world.block_entities.len() || !chunk_changes.is_empty() {
        let mut removed_pos = Vec::new();
        for &pos in prev.block_entities.keys() {
            if !(*world.block_entities).contains_key(&pos) {
                removed_pos.push(pos);
            }
        }
        for pos in removed_pos {
            prev.block_entities.remove(&pos);
            prev.be_encoded_tags.remove(&pos);
            prev.beehive_ticks_delta.remove(&pos);
            prev.be_dirty_since_hdr = true;
            if !force_full {
                changes.push((pos, None));
            }
        }
        for &(cpos, _) in chunk_changes {
            for &pos in world.block_entities.in_chunk(cpos) {
                candidates.insert(pos);
            }
        }
        if prev.block_entities.len() != world.block_entities.len() {
            for &pos in world.block_entities.keys() {
                if !prev.block_entities.contains_key(&pos) {
                    candidates.insert(pos);
                }
            }
        }
    }

    for &cpos in world.modified.iter() {
        for &pos in world.block_entities.in_chunk(cpos) {
            candidates.insert(pos);
        }
    }
    for &pos in hoppers.keys() {
        candidates.insert(pos);
    }
    for &pos in lid_openers.keys() {
        candidates.insert(pos);
    }
    for &pos in world.chest_openers.keys() {
        candidates.insert(pos);
    }
    if any_menu_open {
        for &(px, pz) in player_chunks {
            for dz in -2..=2 {
                for dx in -2..=2 {
                    for &pos in world.block_entities.in_chunk((px + dx, pz + dz)) {
                        candidates.insert(pos);
                    }
                }
            }
        }
    }

    let tickers = world.block_entities.ticker_slots();
    for &(pos, _) in tickers.iter() {
        if world.block_entities.is_asleep(&pos) {
            continue;
        }
        if is_active_dim && !game.block_ticking_at(pos.0, pos.2) {
            continue;
        }
        candidates.insert(pos);
    }

    let facts = game.res.facts();
    let mut ticked_hives: Vec<(i32, i32, i32)> = Vec::new();
    for pos in candidates {
        let Some(be) = world.block_entities.get(&pos) else {
            if prev.block_entities.remove(&pos).is_some() {
                prev.be_encoded_tags.remove(&pos);
                prev.beehive_ticks_delta.remove(&pos);
                prev.be_dirty_since_hdr = true;
                if !force_full {
                    changes.push((pos, None));
                }
            }
            continue;
        };
        if let BlockEntity::Beehive(live_hive) = be {
            if let Some(prev_arc) = prev.block_entities.get(&pos)
                && let BlockEntity::Beehive(base_hive) = prev_arc.as_ref()
                && live_hive.flower == base_hive.flower
                && live_hive.bees.len() == base_hive.bees.len()
                && live_hive.bees.iter().zip(base_hive.bees.iter()).all(|(a, b)| {
                    a.min_ticks_in_hive == b.min_ticks_in_hive && a.entity_data == b.entity_data
                })
            {
                let d = prev.beehive_ticks_delta.get(&pos).copied().unwrap_or(0);
                if live_hive
                    .bees
                    .iter()
                    .zip(base_hive.bees.iter())
                    .all(|(a, b)| a.ticks_in_hive == b.ticks_in_hive.wrapping_add(d))
                {
                    continue;
                }
                if !live_hive.bees.is_empty()
                    && live_hive.bees.iter().zip(base_hive.bees.iter()).all(|(a, b)| {
                        a.ticks_in_hive == b.ticks_in_hive.wrapping_add(d.wrapping_add(1))
                    })
                {
                    prev.beehive_ticks_delta.insert(pos, d.wrapping_add(1));
                    prev.be_dirty_since_hdr = true;
                    if !force_full {
                        ticked_hives.push(pos);
                    }
                    continue;
                }
            }
            prev.beehive_ticks_delta.remove(&pos);
            prev.be_encoded_tags.remove(&pos);
            let arc = Arc::new(be.clone());
            prev.block_entities.insert(pos, Arc::clone(&arc));
            prev.be_dirty_since_hdr = true;
            if !force_full {
                changes.push((pos, Some(arc)));
            }
            continue;
        }
        prev.beehive_ticks_delta.remove(&pos);
        let is_new = !prev.block_entities.contains_key(&pos);
        let block_name = &facts.get(world.block(pos.0, pos.1, pos.2)).name;
        let encoded = block_entity_encode::encode(pos, be, block_name.as_ref());
        let unchanged = !is_new
            && prev
                .be_encoded_tags
                .get(&pos)
                .is_some_and(|old_tag| *old_tag == encoded);
        if !unchanged {
            prev.be_encoded_tags.insert(pos, encoded);
            let arc = Arc::new(be.clone());
            prev.block_entities.insert(pos, Arc::clone(&arc));
            prev.be_dirty_since_hdr = true;
            if !force_full {
                changes.push((pos, Some(arc)));
            }
        }
    }

    let beehive_ticking = if ticked_hives.is_empty() {
        prev.beehive_ticking = None;
        empty_beehive_ticking()
    } else {
        ticked_hives.sort_unstable();
        if let Some(p) = &prev.beehive_ticking
            && **p == ticked_hives
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(ticked_hives);
            prev.beehive_ticking = Some(Arc::clone(&arc));
            arc
        }
    };

    (changes, beehive_ticking)
}

pub fn diff_persist_raw_cow(
    live: &HashMap<u32, Tag>,
    prev: &mut CowLevelPrev,
    force_full: bool,
) -> Vec<(u32, Option<Arc<Tag>>)> {
    let mut changes = Vec::new();
    let mut removed = Vec::new();
    for &id in prev.persist_raw.keys() {
        if !live.contains_key(&id) {
            removed.push(id);
        }
    }
    for id in removed {
        prev.persist_raw.remove(&id);
        prev.persist_raw_dirty = true;
        if !force_full {
            changes.push((id, None));
        }
    }
    for (&id, tag) in live.iter() {
        let same = prev.persist_raw.get(&id).is_some_and(|p| **p == *tag);
        if !same {
            let arc = Arc::new(tag.clone());
            prev.persist_raw.insert(id, Arc::clone(&arc));
            prev.persist_raw_dirty = true;
            if !force_full {
                changes.push((id, Some(arc)));
            }
        }
    }
    changes
}

pub fn diff_persist_uuids_cow(
    live: &HashMap<u32, [i32; 4]>,
    prev: &mut CowLevelPrev,
    force_full: bool,
) -> Vec<(u32, Option<[i32; 4]>)> {
    let mut changes = Vec::new();
    let mut removed = Vec::new();
    for &id in prev.persist_uuids.keys() {
        if !live.contains_key(&id) {
            removed.push(id);
        }
    }
    for id in removed {
        prev.persist_uuids.remove(&id);
        prev.persist_uuids_dirty = true;
        if !force_full {
            changes.push((id, None));
        }
    }
    for (&id, &u) in live.iter() {
        if prev.persist_uuids.get(&id).copied() != Some(u) {
            prev.persist_uuids.insert(id, u);
            prev.persist_uuids_dirty = true;
            if !force_full {
                changes.push((id, Some(u)));
            }
        }
    }
    changes
}

pub fn diff_inhabited_cow(
    live: &FxHashMap<(i32, i32), i64>,
    prev: &mut CowLevelPrev,
    force_full: bool,
) -> (Vec<((i32, i32), Option<i64>)>, Arc<Vec<(i32, i32)>>) {
    let mut changes = Vec::new();
    let mut removed = Vec::new();
    for &k in prev.inhabited.keys() {
        if !live.contains_key(&k) {
            removed.push(k);
        }
    }
    if force_full {
        for k in removed {
            prev.inhabited.remove(&k);
            prev.inhabited_dirty_since_hdr = true;
        }
        for (&k, &v) in live.iter() {
            if prev.inhabited.get(&k).copied() != Some(v) {
                prev.inhabited.insert(k, v);
                prev.inhabited_dirty_since_hdr = true;
            }
        }
        return (changes, empty_inhabited_ticking());
    }

    let mut plus_one_count = 0usize;
    let mut explicit_updates: Vec<((i32, i32), i64)> = Vec::new();
    for (&k, &v) in live.iter() {
        match prev.inhabited.get(&k).copied() {
            Some(old) if old == v => {}
            Some(old) if v == old.wrapping_add(1) => {
                plus_one_count += 1;
            }
            None if v == 1 => {
                plus_one_count += 1;
            }
            _ => {
                explicit_updates.push((k, v));
            }
        }
    }

    let ticking = if plus_one_count == 0 {
        prev.inhabited_ticking = None;
        empty_inhabited_ticking()
    } else if let Some(cached) = prev.inhabited_ticking.as_ref()
        && cached.len() == plus_one_count
        && cached.iter().all(|&k| {
            live.get(&k).copied() == Some(prev.inhabited.get(&k).copied().unwrap_or(0).wrapping_add(1))
        })
    {
        Arc::clone(cached)
    } else {
        let mut keys = Vec::with_capacity(plus_one_count);
        for (&k, &v) in live.iter() {
            let expected = prev.inhabited.get(&k).copied().unwrap_or(0).wrapping_add(1);
            if v == expected && prev.inhabited.get(&k).copied() != Some(v) {
                keys.push(k);
            }
        }
        keys.sort_unstable();
        let arc = Arc::new(keys);
        prev.inhabited_ticking = Some(Arc::clone(&arc));
        arc
    };

    for k in removed {
        prev.inhabited.remove(&k);
        prev.inhabited_dirty_since_hdr = true;
        changes.push((k, None));
    }
    for &k in ticking.iter() {
        let next = prev.inhabited.get(&k).copied().unwrap_or(0).wrapping_add(1);
        prev.inhabited.insert(k, next);
        prev.inhabited_dirty_since_hdr = true;
    }
    for (k, v) in explicit_updates {
        prev.inhabited.insert(k, v);
        prev.inhabited_dirty_since_hdr = true;
        changes.push((k, Some(v)));
    }
    (changes, ticking)
}

pub fn collect_dim_player_chunks(game: &Game<'_>, dim: Dim) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    let dim_id = dim.id();
    if let Some(host) = &game.lan {
        for g in host.hub.guests.iter() {
            if g.placed && g.dimension == dim_id {
                out.push((
                    g.position[0].floor() as i32 >> 4,
                    g.position[2].floor() as i32 >> 4,
                ));
            }
        }
    }
    if out.is_empty()
        && game.dim == dim
        && let Some(p) = &game.player
    {
        out.push((
            p.position.x.floor() as i32 >> 4,
            p.position.z.floor() as i32 >> 4,
        ));
    }
    out
}

pub fn diff_be_tick_meta_cow(
    world: &horizon_client::world::World,
    prev: &mut CowLevelPrev,
    force_full: bool,
) -> (Arc<Vec<(i32, i32, i32)>>, Arc<Vec<(i32, i32, i32)>>) {
    let slots = world.block_entities.ticker_slots();
    let mut same_order = !force_full
        && prev
            .be_ticker_order
            .as_ref()
            .is_some_and(|p| p.len() == slots.len() && p.iter().zip(slots.iter()).all(|(a, (b, _))| a == b));
    let be_ticker_order = if same_order {
        Arc::clone(prev.be_ticker_order.as_ref().unwrap())
    } else {
        let ord: Vec<(i32, i32, i32)> = slots.iter().map(|&(pos, _)| pos).collect();
        let arc = Arc::new(ord);
        prev.be_ticker_order = Some(Arc::clone(&arc));
        same_order = false;
        arc
    };

    let mut asleep: Vec<(i32, i32, i32)> = Vec::new();
    let mut seen_asleep = HashSet::new();
    for &(pos, _) in slots.iter() {
        if world.block_entities.is_asleep(&pos) && seen_asleep.insert(pos) {
            asleep.push(pos);
        }
    }
    let mut extra_asleep: Vec<(i32, i32, i32)> = world
        .block_entities
        .keys()
        .copied()
        .filter(|p| !seen_asleep.contains(p) && world.block_entities.is_asleep(p))
        .collect();
    if !extra_asleep.is_empty() {
        extra_asleep.sort_unstable();
        asleep.extend(extra_asleep);
    }

    let be_asleep = if same_order
        && let Some(prev_asleep) = &prev.be_asleep
        && **prev_asleep == asleep
    {
        Arc::clone(prev_asleep)
    } else {
        let arc = Arc::new(asleep);
        prev.be_asleep = Some(Arc::clone(&arc));
        arc
    };

    (be_ticker_order, be_asleep)
}

pub fn stats_match_with_ticking(
    base: &BTreeMap<String, BTreeMap<String, i32>>,
    live: &BTreeMap<String, BTreeMap<String, i32>>,
    ticking: &[(String, String)],
) -> Option<i32> {
    if base.len() != live.len() || ticking.is_empty() {
        return None;
    }
    let (c0, k0) = &ticking[0];
    let b0 = *base.get(c0)?.get(k0)?;
    let l0 = *live.get(c0)?.get(k0)?;
    let delta = l0.checked_sub(b0)?;
    if delta < 0 {
        return None;
    }
    for (cat, bm) in base {
        let lm = live.get(cat)?;
        if bm.len() != lm.len() {
            return None;
        }
        for (k, &bv) in bm {
            let lv = *lm.get(k)?;
            let is_tick = ticking.iter().any(|(tc, tk)| tc == cat && tk == k);
            let want = if is_tick { bv.wrapping_add(delta) } else { bv };
            if lv != want {
                return None;
            }
        }
    }
    Some(delta)
}

pub fn detect_stats_ticking_keys(
    base: &BTreeMap<String, BTreeMap<String, i32>>,
    prev_delta: i32,
    prev_ticking: &[(String, String)],
    live: &BTreeMap<String, BTreeMap<String, i32>>,
) -> Option<(Vec<(String, String)>, i32)> {
    if base.len() != live.len() {
        return None;
    }
    let mut keys = Vec::new();
    let mut common_step: Option<i32> = None;
    for (cat, bm) in base {
        let lm = live.get(cat)?;
        if bm.len() != lm.len() {
            return None;
        }
        for (k, &bv) in bm {
            let lv = *lm.get(k)?;
            let prev_v = if prev_delta != 0
                && prev_ticking.iter().any(|(tc, tk)| tc == cat && tk == k)
            {
                bv.wrapping_add(prev_delta)
            } else {
                bv
            };
            let diff = lv.checked_sub(prev_v)?;
            if diff != 0 {
                if diff < 0 || keys.len() >= 8 {
                    return None;
                }
                match common_step {
                    None => common_step = Some(diff),
                    Some(s) if s != diff => return None,
                    _ => {}
                }
                keys.push((cat.clone(), k.clone()));
            }
        }
    }
    let step = common_step?;
    if prev_delta == 0 {
        Some((keys, step))
    } else {
        None
    }
}

pub fn guest_play_eq_ignoring_attack_ticks(
    a: &GuestPlayContinuitySnapshot,
    b: &GuestPlayContinuitySnapshot,
) -> bool {
    a.mining == b.mining
        && a.destroy_delay == b.destroy_delay
        && a.digging == b.digging
        && a.dig_elapsed == b.dig_elapsed
        && a.has_dig_clock == b.has_dig_clock
        && a.destroy_pos == b.destroy_pos
        && a.delayed == b.delayed
        && a.last_progress == b.last_progress
        && a.attack_item == b.attack_item
        && a.swing == b.swing
        && a.using == b.using
        && a.use_duration == b.use_duration
        && a.use_delay == b.use_delay
        && a.use_ticks_set == b.use_ticks_set
        && a.use_start_item == b.use_start_item
}

#[inline]
fn world_clock_meta_eq(
    a: &super::super::chat::WorldClock,
    b: &super::super::chat::WorldClock,
) -> bool {
    a.partial.to_bits() == b.partial.to_bits()
        && a.rate.to_bits() == b.rate.to_bits()
        && a.paused == b.paused
}

pub fn command_clocks_match_with_ticking(
    base: &BTreeMap<String, (i64, super::super::chat::WorldClock)>,
    live: &BTreeMap<String, (i64, super::super::chat::WorldClock)>,
    ticking: &[String],
) -> Option<i64> {
    if base.len() != live.len() || ticking.is_empty() {
        return None;
    }
    let k0 = &ticking[0];
    let (bt0, _) = base.get(k0)?;
    let (lt0, _) = live.get(k0)?;
    let delta = lt0.checked_sub(*bt0)?;
    if delta < 0 {
        return None;
    }
    for (k, (bt, bc)) in base {
        let (lt, lc) = live.get(k)?;
        if !world_clock_meta_eq(bc, lc) {
            return None;
        }
        let want = if ticking.iter().any(|tk| tk == k) {
            bt.wrapping_add(delta)
        } else {
            *bt
        };
        if *lt != want {
            return None;
        }
    }
    Some(delta)
}

pub fn detect_command_clocks_ticking(
    base: &BTreeMap<String, (i64, super::super::chat::WorldClock)>,
    prev_delta: i64,
    prev_ticking: &[String],
    live: &BTreeMap<String, (i64, super::super::chat::WorldClock)>,
) -> Option<(Vec<String>, i64)> {
    if base.len() != live.len() || prev_delta != 0 {
        return None;
    }
    let mut keys = Vec::new();
    let mut common_step: Option<i64> = None;
    for (k, (bt, bc)) in base {
        let (lt, lc) = live.get(k)?;
        if !world_clock_meta_eq(bc, lc) {
            return None;
        }
        let prev_t = if prev_delta != 0 && prev_ticking.iter().any(|tk| tk == k) {
            bt.wrapping_add(prev_delta)
        } else {
            *bt
        };
        let diff = lt.checked_sub(prev_t)?;
        if diff != 0 {
            if diff < 0 {
                return None;
            }
            match common_step {
                None => common_step = Some(diff),
                Some(s) if s != diff => return None,
                _ => {}
            }
            keys.push(k.clone());
        }
    }
    let step = common_step?;
    Some((keys, step))
}

pub fn cow_capture_command_clocks(
    live: &BTreeMap<String, (i64, super::super::chat::WorldClock)>,
    prev: &mut CowGlobalPrev,
) -> (
    Arc<BTreeMap<String, (i64, super::super::chat::WorldClock)>>,
    Arc<Vec<String>>,
    i64,
) {
    if live.is_empty() {
        prev.command_clocks = None;
        prev.command_clocks_ticking = None;
        prev.command_clocks_last_delta = 0;
        return (empty_command_clocks(), empty_command_clocks_ticking(), 0);
    }
    if let Some(p) = &prev.command_clocks {
        let exact = p.len() == live.len()
            && p.iter()
                .zip(live.iter())
                .all(|((ka, (ta, ca)), (kb, (tb, cb)))| {
                    ka == kb && ta == tb && world_clock_meta_eq(ca, cb)
                });
        if exact {
            prev.command_clocks_last_delta = 0;
            return (
                Arc::clone(p),
                prev.command_clocks_ticking
                    .as_ref()
                    .map_or_else(empty_command_clocks_ticking, Arc::clone),
                0,
            );
        }
        if let Some(pt) = &prev.command_clocks_ticking
            && let Some(delta) = command_clocks_match_with_ticking(p, live, pt)
        {
            prev.command_clocks_last_delta = delta;
            return (Arc::clone(p), Arc::clone(pt), delta);
        }
        if let Some((keys, delta)) = detect_command_clocks_ticking(
            p,
            prev.command_clocks_last_delta,
            prev.command_clocks_ticking
                .as_deref()
                .map_or(&[], Vec::as_slice),
            live,
        ) {
            let t_arc = Arc::new(keys);
            prev.command_clocks_ticking = Some(Arc::clone(&t_arc));
            prev.command_clocks_last_delta = delta;
            return (Arc::clone(p), t_arc, delta);
        }
    }
    let arc = Arc::new(live.clone());
    prev.command_clocks = Some(Arc::clone(&arc));
    prev.command_clocks_ticking = None;
    prev.command_clocks_last_delta = 0;
    (arc, empty_command_clocks_ticking(), 0)
}

