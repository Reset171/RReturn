use super::super::{Dim, Game};
use super::disk_persist::*;
use super::disk_schema::*;
use super::rrtl::rrtl_decode_tag_bytes;
use super::scrub_disk_codec::*;
use super::snapshots::*;
use super::types::*;
use horizon_client::{chunk::Chunk, containers::BlockEntity, fast_hash::FxHashMap};
use horizon_core::{
    position::BlockPos,
    ticks::{ChunkTicks, SavedTick, ScheduledTick, TickPriority, TickTypeId},
};
use horizon_mod_runtime::attachments::Attachments;
use horizon_world::{
    level::{BlockEventData, BlockId, MovingPiston},
    nbt::Tag,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    sync::Arc,
};

pub fn decode_chunk_ticks_bin(entries: &[DiskChunkTicksEntry]) -> HashMap<(i32, i32), ChunkTicks> {
    let mut out = HashMap::with_capacity(entries.len());
    for entry in entries {
        let mut ct = if !entry.pending.is_empty() {
            let saved: Vec<SavedTick> = entry
                .pending
                .iter()
                .map(|t| SavedTick {
                    kind: TickTypeId(t.kind),
                    pos: BlockPos::new(t.pos[0], t.pos[1], t.pos[2]),
                    delay: t.delay,
                    priority: TickPriority::by_value(i32::from(t.priority)),
                })
                .collect();
            ChunkTicks::from_saved(saved)
        } else {
            ChunkTicks::default()
        };
        for t in &entry.queued {
            let _ = ct.schedule(ScheduledTick {
                kind: TickTypeId(t.kind),
                pos: BlockPos::new(t.pos[0], t.pos[1], t.pos[2]),
                trigger_tick: t.trigger_tick,
                priority: TickPriority::by_value(i32::from(t.priority)),
                sub_tick_order: t.sub_tick_order,
            });
        }
        out.insert((entry.cx, entry.cz), ct);
    }
    out
}

pub struct HydratedChunksResult {
    pub chunks: FxHashMap<(i32, i32), Arc<Chunk>>,
    pub block_entities: FxHashMap<(i32, i32, i32), BlockEntity>,
    pub be_ticker_order: Vec<(i32, i32, i32)>,
    pub be_asleep: Vec<(i32, i32, i32)>,
    pub block_names: FxHashMap<(i32, i32, i32), Tag>,
    pub be_attachments: Vec<((i32, i32, i32), Attachments)>,
    pub world_attachments: Attachments,
    pub forced_chunks: HashSet<(i32, i32)>,
    pub inhabited: FxHashMap<(i32, i32), i64>,
    pub chunk_ticks: HashMap<(i32, i32), (ChunkTicks, ChunkTicks)>,
    pub chest_openers: Vec<((i32, i32, i32), (i32, f64))>,
    pub lid_openers: HashMap<(i32, i32, i32), i32>,
    pub lectern_pulses: Vec<((i32, i32, i32), i32)>,
    pub gateway_anims: Vec<([i32; 3], horizon_client::block_entity_anim::EndGateway)>,
    pub comparator_outputs: FxHashMap<BlockPos, i32>,
    pub torch_toggles: Vec<(BlockPos, i64)>,
    pub moving_pistons: Vec<(BlockPos, MovingPiston)>,
    pub piston_pushes: Vec<(BlockPos, MovingPiston, f32)>,
    pub block_events: VecDeque<BlockEventData>,
    pub hoppers: FxHashMap<(i32, i32, i32), super::super::machines::HopperState>,
    pub end_clock: i64,
    pub level_rng: Option<u64>,
    pub level_rng_gaussian: Option<f64>,
    pub random_tick_value: Option<i32>,
    pub raid_runtime: RaidRuntimeSnapshot,
}

pub fn hydrate_chunks_from_disk(
    game: &mut Game<'_>,
    cp_dir: &Path,
    cp_save: &horizon_client::save::SaveDir,
    dim: Dim,
    snap: &TimelineSnapshot,
    level_meta: Option<&DiskLevelMeta>,
) -> Option<HydratedChunksResult> {
    let mut candidate_set: HashSet<(i32, i32)> = HashSet::new();
    let mut disk_level_rng: Option<u64> = None;
    let mut disk_level_rng_gaussian: Option<f64> = None;
    let mut disk_random_tick_value: Option<i32> = None;
    let mut disk_end_clock: i64 = 0;
    let mut disk_comparator_outputs = FxHashMap::default();
    let mut disk_torch_toggles = Vec::new();
    let mut disk_moving_pistons = Vec::new();
    let mut disk_piston_pushes = Vec::new();
    let mut disk_block_events = VecDeque::new();
    let mut disk_chest_openers: Vec<((i32, i32, i32), (i32, f64))> = Vec::new();
    let mut disk_lid_openers: HashMap<(i32, i32, i32), i32> = HashMap::new();
    let mut disk_lectern_pulses: Vec<((i32, i32, i32), i32)> = Vec::new();
    let mut disk_gateway_anims: Vec<([i32; 3], horizon_client::block_entity_anim::EndGateway)> =
        Vec::new();
    let mut disk_hoppers: FxHashMap<(i32, i32, i32), super::super::machines::HopperState> =
        FxHashMap::default();
    let mut has_disk_block_ticks = false;
    let mut disk_block_ticks: HashMap<(i32, i32), ChunkTicks> = HashMap::new();
    let mut has_disk_fluid_ticks = false;
    let mut disk_fluid_ticks: HashMap<(i32, i32), ChunkTicks> = HashMap::new();
    let mut disk_inhabited: FxHashMap<(i32, i32), i64> = FxHashMap::default();
    let mut has_disk_inhabited = false;
    let mut disk_be_ticker_order: Vec<(i32, i32, i32)> = Vec::new();
    let mut disk_be_asleep: Vec<(i32, i32, i32)> = Vec::new();
    let mut disk_raid_runtime = RaidRuntimeSnapshot::default();

    if let Some(lm) = level_meta {
        candidate_set.extend(lm.loaded_chunks.iter().copied());
        disk_level_rng = Some(lm.level_rng);
        disk_level_rng_gaussian = lm.level_rng_gaussian.map(f64::from_bits);
        disk_random_tick_value = Some(lm.random_tick_value);
        disk_end_clock = lm.end_clock;
        for &(p, out) in &lm.comparator_outputs {
            disk_comparator_outputs.insert(BlockPos::new(p[0], p[1], p[2]), out);
        }
        for &(p, time) in &lm.torch_toggles {
            disk_torch_toggles.push((BlockPos::new(p[0], p[1], p[2]), time));
        }
        for &(p, mp) in &lm.moving_pistons {
            disk_moving_pistons.push((BlockPos::new(p[0], p[1], p[2]), mp.to_live()));
        }
        for &(p, mp, next_p) in &lm.piston_pushes {
            disk_piston_pushes.push((BlockPos::new(p[0], p[1], p[2]), mp.to_live(), next_p));
        }
        for &(p, blk, pa, pb) in &lm.block_events {
            disk_block_events.push_back(BlockEventData {
                pos: BlockPos::new(p[0], p[1], p[2]),
                block: BlockId(blk),
                param_a: pa,
                param_b: pb,
                note_override: None,
            });
        }
        for &(p, count, range_bits) in &lm.chest_openers {
            disk_chest_openers.push(((p[0], p[1], p[2]), (count, f64::from_bits(range_bits))));
        }
        for &(p, c) in &lm.lid_openers {
            disk_lid_openers.insert((p[0], p[1], p[2]), c);
        }
        for &(p, t) in &lm.lectern_pulses {
            disk_lectern_pulses.push(((p[0], p[1], p[2]), t));
        }
        for &(pos, age, cd) in &lm.gateway_anims {
            disk_gateway_anims.push((
                pos,
                horizon_client::block_entity_anim::EndGateway {
                    age,
                    teleport_cooldown: cd,
                },
            ));
        }
        for &(p, cd) in &lm.hoppers {
            let tag = Tag::compound([("TransferCooldown", Tag::Int(cd))]);
            disk_hoppers.insert(
                (p[0], p[1], p[2]),
                super::super::machines::HopperState::load(&tag),
            );
        }
        has_disk_block_ticks = true;
        disk_block_ticks = decode_chunk_ticks_bin(&lm.chunk_block_ticks);
        has_disk_fluid_ticks = true;
        disk_fluid_ticks = decode_chunk_ticks_bin(&lm.chunk_fluid_ticks);
        has_disk_inhabited = true;
        for &(k, v) in &lm.inhabited {
            disk_inhabited.insert(k, v);
        }
        disk_be_ticker_order = lm
            .be_ticker_order
            .iter()
            .map(|&p| (p[0], p[1], p[2]))
            .collect();
        disk_be_asleep = lm.be_asleep.iter().map(|&p| (p[0], p[1], p[2])).collect();
        if lm.raid_runtime.present {
            disk_raid_runtime = RaidRuntimeSnapshot {
                present: true,
                loaded: lm.raid_runtime.loaded,
                omen_position: lm.raid_runtime.omen_position,
                omen_loaded: lm.raid_runtime.omen_loaded,
                unseeded: lm
                    .raid_runtime
                    .unseeded
                    .as_ref()
                    .map(|v| v.iter().map(|&(id, p)| (id, p as usize)).collect()),
                bar_hurts: lm.raid_runtime.bar_hurts.clone(),
                homes: lm
                    .raid_runtime
                    .homes
                    .iter()
                    .map(|(id, at, beds)| (*id, *at, Arc::new(beds.clone())))
                    .collect(),
            };
        }
    } else if dim == Dim::Overworld {
        disk_lid_openers = snap.lid_openers.clone();
        disk_lectern_pulses = snap.lectern_pulses.clone();
    }

    if game.dim == dim {
        candidate_set.extend(game.world.chunks.keys().copied());
    } else if let Some(parked) = game.levels.parked.get(&dim) {
        candidate_set.extend(parked.world.chunks.keys().copied());
    }

    for g in snap.guests.values() {
        if Dim::from_id(&g.dimension) == dim {
            let gx = (g.position[0].floor() as i32) >> 4;
            let gz = (g.position[2].floor() as i32) >> 4;
            for dz in -3..=3 {
                for dx in -3..=3 {
                    candidate_set.insert((gx + dx, gz + dz));
                }
            }
        }
    }

    let mut candidate_chunks: Vec<(i32, i32)> = candidate_set.into_iter().collect();
    candidate_chunks.sort_unstable();

    let mut chunks = FxHashMap::default();
    let mut block_entities = FxHashMap::default();
    let mut block_names: FxHashMap<(i32, i32, i32), Tag> = FxHashMap::default();
    let mut be_attachments = Vec::new();
    let mut inhabited = FxHashMap::default();
    let mut chunk_ticks = HashMap::new();

    let mut loaded_from_fast = false;
    if has_disk_block_ticks
        && has_disk_fluid_ticks
        && has_disk_inhabited
        && let Some(fast) = read_fast_chunks_file(cp_dir)
        && let Some(fast_dim) = fast.dims.into_iter().find(|d| d.dim == dim.id())
        && !fast_dim.chunks.is_empty()
    {
        let decoded_pool = decode_section_pool_parallel(&fast.section_pool);
        let mut fast_ok = true;
        chunks.reserve(fast_dim.chunks.len());
        chunk_ticks.reserve(fast_dim.chunks.len());
        for ((cx, cz), pc) in &fast_dim.chunks {
            let Some(mut disk_chunk) = disk_to_pooled_chunk(pc, &decoded_pool) else {
                fast_ok = false;
                break;
            };
            if let Some(&val) = disk_inhabited.get(&(*cx, *cz)) {
                inhabited.insert((*cx, *cz), val);
            }
            let b_ticks = disk_block_ticks.remove(&(*cx, *cz)).unwrap_or_default();
            let f_ticks = disk_fluid_ticks.remove(&(*cx, *cz)).unwrap_or_default();
            chunk_ticks.insert((*cx, *cz), (b_ticks, f_ticks));

            let live_chunk_opt = if game.dim == dim {
                game.world.chunks.get(&(*cx, *cz))
            } else {
                game.levels
                    .parked
                    .get(&dim)
                    .and_then(|p| p.world.chunks.get(&(*cx, *cz)))
            };

            let mut all_live = false;
            if let Some(live_chunk) = live_chunk_opt {
                all_live = live_chunk.sections.len() == disk_chunk.sections.len()
                    && live_chunk.lit == disk_chunk.lit
                    && live_chunk.light_loaded == disk_chunk.light_loaded
                    && live_chunk.fresh == disk_chunk.fresh
                    && live_chunk.generated == disk_chunk.generated;
                for (s_idx, disk_sec) in disk_chunk.sections.iter_mut().enumerate() {
                    if let Some(live_sec) = live_chunk.sections.get(s_idx)
                        && live_sec.blocks == disk_sec.blocks
                        && live_sec.biomes == disk_sec.biomes
                        && live_sec.light.same_as(&disk_sec.light)
                    {
                        *disk_sec = Arc::clone(live_sec);
                    } else {
                        all_live = false;
                    }
                }
            }
            let chunk_arc = if all_live && let Some(live_chunk) = live_chunk_opt {
                Arc::clone(live_chunk)
            } else {
                Arc::new(disk_chunk)
            };
            chunks.insert((*cx, *cz), chunk_arc);
        }

        if fast_ok {
            for (pos, bytes) in fast_dim.block_names {
                if let Some(tag) = rrtl_decode_tag_bytes(&bytes) {
                    block_names.insert(pos, tag);
                }
            }
            for (pos, bytes) in fast_dim.be_attachments {
                if let Some(Tag::Compound(map)) = rrtl_decode_tag_bytes(&bytes) {
                    be_attachments.push((pos, Attachments::from_nbt(map)));
                }
            }
            loaded_from_fast = true;
        } else {
            chunks.clear();
            inhabited.clear();
            chunk_ticks.clear();
            if let Some(lm) = level_meta {
                disk_block_ticks = decode_chunk_ticks_bin(&lm.chunk_block_ticks);
                disk_fluid_ticks = decode_chunk_ticks_bin(&lm.chunk_fluid_ticks);
            }
        }
    }

    if !loaded_from_fast {
        for &(cx, cz) in &candidate_chunks {
            let Some(mut disk_chunk) =
                cp_save.load(cx, cz, game.pack.assets.registry, game.res.biomes())
            else {
                continue;
            };
            for &(pos, ref be) in &disk_chunk.block_entities {
                block_entities.insert(pos, be.clone());
            }
            for &(pos, ref name) in &disk_chunk.block_names {
                block_names.insert(pos, name.clone());
            }
            if let Some(saved) = disk_chunk.saved.as_deref() {
                if !has_disk_inhabited
                    && let Some(Tag::Long(t)) = saved.root.get(&"InhabitedTime".into())
                {
                    inhabited.insert((cx, cz), *t);
                }
                be_attachments.extend(saved.block_entity_attachments.iter().cloned());
            }
            if has_disk_inhabited
                && let Some(&val) = disk_inhabited.get(&(cx, cz))
            {
                inhabited.insert((cx, cz), val);
            }
            let b_ticks = if has_disk_block_ticks {
                disk_block_ticks.remove(&(cx, cz)).unwrap_or_default()
            } else if let Some(saved) = disk_chunk.saved.as_deref() {
                let mut bt = ChunkTicks::from_saved(saved.block_ticks.clone());
                bt.unpack(snap.game_time);
                bt
            } else {
                ChunkTicks::default()
            };
            let f_ticks = if has_disk_fluid_ticks {
                disk_fluid_ticks.remove(&(cx, cz)).unwrap_or_default()
            } else if let Some(saved) = disk_chunk.saved.as_deref() {
                let mut ft = ChunkTicks::from_saved(saved.fluid_ticks.clone());
                ft.unpack(snap.game_time);
                ft
            } else {
                ChunkTicks::default()
            };
            chunk_ticks.insert((cx, cz), (b_ticks, f_ticks));

            let live_chunk_opt = if game.dim == dim {
                game.world.chunks.get(&(cx, cz))
            } else {
                game.levels
                    .parked
                    .get(&dim)
                    .and_then(|p| p.world.chunks.get(&(cx, cz)))
            };

            if let Some(live_chunk) = live_chunk_opt {
                for (s_idx, disk_sec) in disk_chunk.sections.iter_mut().enumerate() {
                    if let Some(live_sec) = live_chunk.sections.get(s_idx)
                        && live_sec.blocks == disk_sec.blocks
                        && live_sec.biomes == disk_sec.biomes
                        && live_sec.light.same_as(&disk_sec.light)
                    {
                        *disk_sec = Arc::clone(live_sec);
                    }
                }
            }
            chunks.insert((cx, cz), Arc::new(disk_chunk));
        }
    }

    if chunks.is_empty() {
        return None;
    }

    let forced_chunks = cp_save.load_forced_chunks();
    let world_attachments = cp_save.load_attachments();

    Some(HydratedChunksResult {
        chunks,
        block_entities,
        be_ticker_order: disk_be_ticker_order,
        be_asleep: disk_be_asleep,
        block_names,
        be_attachments,
        world_attachments,
        forced_chunks,
        inhabited,
        chunk_ticks,
        chest_openers: disk_chest_openers,
        lid_openers: disk_lid_openers,
        lectern_pulses: disk_lectern_pulses,
        gateway_anims: disk_gateway_anims,
        comparator_outputs: disk_comparator_outputs,
        torch_toggles: disk_torch_toggles,
        moving_pistons: disk_moving_pistons,
        piston_pushes: disk_piston_pushes,
        block_events: disk_block_events,
        hoppers: disk_hoppers,
        end_clock: disk_end_clock,
        level_rng: disk_level_rng,
        level_rng_gaussian: disk_level_rng_gaussian,
        random_tick_value: disk_random_tick_value,
        raid_runtime: disk_raid_runtime,
    })
}