use super::super::{
    Dim, ExperienceOrb, FallingBlock, Game, ItemEntity, Mob,
    commands::OtherEntity,
    dragon::Crystal,
};
use super::scrub_audio::resolve_and_prewarm_sound;
use super::scrub_continuity::{
    ClientContinuityTick, capture_client_continuity_tick, clear_client_continuity,
    snapshot_hand_continuity_range, trim_client_continuity_before,
    truncate_client_continuity_after,
};
use super::scrub_disk_client_codec::{
    client_blocks_from_frame, client_cont_to_disk, client_frame_to_disk, disk_blocks_to_live,
};
use super::scrub_disk_pools_codec::{
    apply_disk_pools_to_ring, client_pools_to_disk, hydrate_pending_particle_templates,
};
use super::scrub_disk_store::{
    SCRUB_DISK_CLIENT_MIN_TICK, SCRUB_DISK_INDEX_REV, SCRUB_DISK_WORLD_GEN,
    scrub_disk_get_client_blocks, scrub_disk_get_client_decoded, scrub_disk_is_open,
    scrub_disk_list_client_segs, scrub_disk_load_client_pools, scrub_disk_prefetch_client,
    scrub_disk_save_client_pools, scrub_disk_spill_client_segment, scrub_disk_truncate_after,
    scrub_disk_warm_client_blocks,
};
use super::scrub_disk_types::{
    DiskClientContinuityTick, DiskClientFrame, DiskClientSegBlocks, DiskClientSegFull,
    DiskClientSegMeta, DiskClientTickBlocks, DiskParticleTemplate,
};
use super::scrub_visual_fx::{capture_client_visual_fx, visual_fx_eq, ClientVisualFxSnapshot};
use super::scrub_perf::*;
use super::snapshots::{
    BreathSnapshot, DragonSnapshot, RocketSnapshot, TridentSnapshot, get_rollback_epoch,
};
use super::types::scrub_max_history_ticks;
use super::ui_snapshot::*;
use horizon_client::{
    block_entity_anim::BlockEntityAnims,
    boss_overlay::BossOverlay,
    chunk::{Chunk, Section},
    containers::BlockEntity,
    entities::{ArmorStand, Cushion, Experience, ItemFrame, Painting},
    fast_hash::FxHashMap,
    items::ItemStack,
    lan::abilities::PlayerAbilities,
    particles::Particle,
    world::Weather,
    worldborder::WorldBorder,
};
use horizon_core::geometry::Vec3;
use horizon_gameplay::{
    boats::Boat,
    minecarts::Minecart,
    tnt::PrimedTnt,
};
use horizon_world::piston_shape::MovingPistonState;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::Ordering,
    },
};


use super::scrub_timeline_types::*;
use super::scrub_timeline::*;

impl ScrubHistoryRing {
    pub fn maybe_seal_client_segment(&mut self) {
        if !self.startup_pools_resolved || self.unsealed_inline_frames <= RRTL_SEGMENT_TICKS {
            return;
        }
        let mut indices = Vec::with_capacity(RRTL_SEGMENT_TICKS);
        let limit = self.frames.len().saturating_sub(1);
        for (i, f) in self.frames.iter().take(limit).enumerate() {
            if matches!(f.particles, ParticleFrameRef::Inline(_)) {
                indices.push(i);
                if indices.len() >= RRTL_SEGMENT_TICKS {
                    break;
                }
            }
        }
        if indices.len() < RRTL_SEGMENT_TICKS {
            return;
        }
        let seg_id = self.next_client_seg_id;
        self.next_client_seg_id += 1;
        let start_tick = self.frames[indices[0]].game_time;
        let end_tick = self.frames[*indices.last().unwrap()].game_time;
        let mut p_batch = Vec::with_capacity(RRTL_SEGMENT_TICKS);
        let mut m_batch = Vec::with_capacity(RRTL_SEGMENT_TICKS);
        let mut wd_batch: Vec<(usize, TickWorldDeltas)> = Vec::new();
        for (offset, &frame_idx) in indices.iter().enumerate() {
            let old_p = std::mem::replace(
                &mut self.frames[frame_idx].particles,
                ParticleFrameRef::RrtlSealed {
                    segment_id: seg_id,
                    offset,
                },
            );
            if let ParticleFrameRef::Inline(states) = old_p {
                p_batch.push(states);
            } else {
                p_batch.push(Vec::new());
            }
            let old_m = std::mem::replace(
                &mut self.frames[frame_idx].mobs,
                MobPoseFrameRef::RrtlSealed {
                    segment_id: seg_id,
                    offset,
                },
            );
            if let MobPoseFrameRef::Inline(mobs) = old_m {
                m_batch.push(mobs);
            } else {
                m_batch.push(Vec::new());
            }
            if matches!(self.frames[frame_idx].world_deltas, WorldDeltasRef::Inline(_)) {
                let old_wd = std::mem::replace(
                    &mut self.frames[frame_idx].world_deltas,
                    WorldDeltasRef::Sealed {
                        segment_id: seg_id,
                        offset,
                    },
                );
                if let WorldDeltasRef::Inline(wd) = old_wd {
                    if wd.is_empty() {
                        self.frames[frame_idx].world_deltas = WorldDeltasRef::None;
                    } else {
                        wd_batch.push((offset, *wd));
                    }
                }
            }
        }
        self.unsealed_inline_frames = self.unsealed_inline_frames.saturating_sub(indices.len());
        rrtl_seal_client_segment(seg_id, start_tick, end_tick, p_batch, m_batch);
        self.seal_client_world_deltas(seg_id, wd_batch);
        let (pm, pe) = self.entity_pool.pool_live_counts();
        let (mob_b, mob_kf_b, part_b, part_kf_b, hand_n) = with_continuity_cell(|c| {
            let r = c.borrow();
            (
                r.mob_bytes,
                r.mob_kf_bytes,
                r.particle_bytes,
                r.particle_kf_bytes,
                r.hand_frames.len(),
            )
        });
        let mut rare_ptrs: horizon_client::fast_hash::FxHashSet<usize> = Default::default();
        let mut dyn_ptrs: horizon_client::fast_hash::FxHashSet<usize> = Default::default();
        let mut inline_sec_ptrs: horizon_client::fast_hash::FxHashSet<usize> = Default::default();
        let mut wd_frames = 0usize;
        let mut misc_frames = 0usize;
        for f in &self.frames {
            rare_ptrs.insert(Arc::as_ptr(&f.rare) as usize);
            if let Some(d) = f.dyn_entities.as_ref() {
                dyn_ptrs.insert(Arc::as_ptr(d) as usize);
            }
            match &f.world_deltas {
                WorldDeltasRef::None => {}
                WorldDeltasRef::Sealed { .. } => {
                    wd_frames += 1;
                }
                WorldDeltasRef::Inline(wd) => {
                    wd_frames += 1;
                    for s in &wd.section_swaps {
                        inline_sec_ptrs.insert(Arc::as_ptr(&s.old_section) as usize);
                        inline_sec_ptrs.insert(Arc::as_ptr(&s.new_section) as usize);
                    }
                }
            }
            if f.misc.is_some() {
                misc_frames += 1;
            }
        }
        let (wd_segs, wd_z, wd_raw) = self.sealed_wd_stats();
        let audio_mb = scrub_audio_cache_bytes() as f64 / 1_048_576.0;
        let cli_line = format!(
            "└── Client Ring: frames={} uniq(rare={}, dyn={}) wd={}(z={:.2}MB/raw={:.2}MB segs={} inl_secs={}) misc={} pool(mobs={}, ents={}) ref_ch={} unl_ch={} audio={:.2}MB cont(hand={}, mob={:.2}MB+kf={:.2}MB, part={:.2}MB+kf={:.2}MB)\n",
            self.frames.len(),
            rare_ptrs.len(),
            dyn_ptrs.len(),
            wd_frames,
            wd_z as f64 / 1_048_576.0,
            wd_raw as f64 / 1_048_576.0,
            wd_segs,
            inline_sec_ptrs.len(),
            misc_frames,
            pm,
            pe,
            self.reference_chunks.len(),
            self.unloaded_chunks.len(),
            audio_mb,
            hand_n,
            mob_b as f64 / 1_048_576.0,
            mob_kf_b as f64 / 1_048_576.0,
            part_b as f64 / 1_048_576.0,
            part_kf_b as f64 / 1_048_576.0,
        );
        set_client_ring_mem_summary(cli_line);
    }

    pub fn rewind_reference_for_dropped_future(&mut self, active_dim: Dim, from_tick_inclusive: i64) {
        let mut section_swaps: FxHashMap<(Dim, i32, i32, usize), Arc<Section>> =
            FxHashMap::default();
        let mut swap_ticks: FxHashMap<(Dim, i32, i32, usize), i64> = FxHashMap::default();
        let mut biome_swaps: FxHashMap<(Dim, i32, i32, usize), PalettedContainer> =
            FxHashMap::default();
        let mut light_swaps: FxHashMap<(Dim, i32, i32, usize), Light> = FxHashMap::default();
        let mut coalesced_blocks: FxHashMap<(Dim, i32, i32, i32), (u32, i64)> =
            FxHashMap::default();

        let mut collected_sounds: Vec<((i64, usize), SoundRecord)> = Vec::new();
        self.collect_sound_records_in_range(from_tick_inclusive, i64::MAX, &mut collected_sounds);
        for (_, s) in collected_sounds {
            if self.carried_sounds.len() < 128
                && !self.carried_sounds.iter().any(|c| c.identifier == s.identifier)
            {
                self.carried_sounds.push(s);
            }
        }

        self.visit_deltas_backward(
            i64::MAX,
            from_tick_inclusive.saturating_sub(1),
            None,
            |gt, dim, bds, ssws, bms, lds| {
                for swap in ssws.iter().rev() {
                    let key = (dim, swap.cx, swap.cz, swap.s_idx);
                    section_swaps.insert(key, Arc::clone(&swap.old_section));
                    swap_ticks.insert(key, gt);
                }
                for b in bms.iter().rev() {
                    biome_swaps.insert((dim, b.cx, b.cz, b.s_idx), b.old_biomes.clone());
                }
                for l in lds.iter().rev() {
                    light_swaps.insert((dim, l.cx, l.cz, l.s_idx), l.old_light.clone());
                }
                for d in bds.iter().rev() {
                    coalesced_blocks.insert((dim, d.x, d.y, d.z), (d.old_state, gt));
                }
            },
        );

        let mut swaps_by_dim_chunk: FxHashMap<(Dim, i32, i32), Vec<(usize, Arc<Section>)>> =
            FxHashMap::default();
        for ((dim, cx, cz, s_idx), target_sec) in section_swaps {
            swaps_by_dim_chunk
                .entry((dim, cx, cz))
                .or_default()
                .push((s_idx, target_sec));
        }

        for ((dim, cx, cz), secs) in swaps_by_dim_chunk {
            if dim != active_dim {
                self.hydrate_disk_dim_snapshot(dim);
            }
            let chunk_map = if dim == active_dim {
                Some(&mut self.reference_chunks)
            } else {
                self.dim_snapshots.get_mut(&dim)
            };
            if let Some(map) = chunk_map
                && let Some(chunk_arc) = map.get_mut(&(cx, cz))
            {
                let chunk = Arc::make_mut(chunk_arc);
                for (s_idx, target_sec) in secs {
                    if let Some(cur_sec) = chunk.sections.get(s_idx)
                        && !Arc::ptr_eq(cur_sec, &target_sec)
                    {
                        let mut values = [0u32; 4096];
                        target_sec.unpack(&mut values);
                        chunk.replace_blocks(s_idx, &values);
                        chunk.sections[s_idx] = target_sec;
                    }
                }
            }
        }

        for ((dim, x, y, z), (old_state, delta_tick)) in coalesced_blocks {
            if dim != active_dim {
                self.hydrate_disk_dim_snapshot(dim);
            }
            let chunk_map = if dim == active_dim {
                Some(&mut self.reference_chunks)
            } else {
                self.dim_snapshots.get_mut(&dim)
            };
            if let Some(map) = chunk_map
                && let Some(chunk_arc) = map.get_mut(&(x >> 4, z >> 4))
            {
                let cx = x >> 4;
                let cz = z >> 4;
                if let Some(s_idx) = chunk_arc.section_index(y)
                    && let Some(&swap_tick) = swap_ticks.get(&(dim, cx, cz, s_idx))
                    && delta_tick >= swap_tick
                {
                    continue;
                }
                Arc::make_mut(chunk_arc).set(x & 15, y, z & 15, old_state);
            }
        }

        for ((dim, cx, cz, s_idx), target_biomes) in biome_swaps {
            if dim != active_dim {
                self.hydrate_disk_dim_snapshot(dim);
            }
            let chunk_map = if dim == active_dim {
                Some(&mut self.reference_chunks)
            } else {
                self.dim_snapshots.get_mut(&dim)
            };
            if let Some(map) = chunk_map
                && let Some(chunk_arc) = map.get_mut(&(cx, cz))
            {
                let chunk = Arc::make_mut(chunk_arc);
                if let Some(sec_arc) = chunk.sections.get_mut(s_idx) {
                    Arc::make_mut(sec_arc).biomes = target_biomes;
                }
            }
        }
        for ((dim, cx, cz, s_idx), target_light) in light_swaps {
            if dim != active_dim {
                self.hydrate_disk_dim_snapshot(dim);
            }
            let chunk_map = if dim == active_dim {
                Some(&mut self.reference_chunks)
            } else {
                self.dim_snapshots.get_mut(&dim)
            };
            if let Some(map) = chunk_map
                && let Some(chunk_arc) = map.get_mut(&(cx, cz))
            {
                let chunk = Arc::make_mut(chunk_arc);
                if let Some(sec_arc) = chunk.sections.get_mut(s_idx) {
                    Arc::make_mut(sec_arc).light = target_light;
                }
            }
        }
    }

    pub fn sync_reference_chunks(&mut self, game: &Game<'_>, chunks_membership_rev: u64) {
        self.reference_chunks = (&*game.world.chunks).clone();
        self.last_world_revision = game.world.revision;
        self.last_chunks_membership_rev = chunks_membership_rev;
        self.last_chunks_touch_cursor = game.world.chunks.touch_cursor();
    }

    pub fn extract_and_advance_chunk_deltas(
        &mut self,
        game: &Game<'_>,
        chunks_membership_rev: u64,
    ) -> (
        Vec<BlockDeltaRecord>,
        Vec<SectionSwapDelta>,
        Vec<BiomeDeltaRecord>,
        Vec<LightDeltaRecord>,
    ) {
        let extracted = extract_chunk_deltas(&self.reference_chunks, &game.world.chunks);
        for (&coord, live_chunk) in game.world.chunks.iter() {
            if let Some(old_chunk) = self.reference_chunks.get(&coord) {
                if !Arc::ptr_eq(live_chunk, old_chunk) {
                    self.reference_chunks.insert(coord, Arc::clone(live_chunk));
                }
            } else {
                if self.unloaded_chunks.remove(&(game.dim, coord.0, coord.1)).is_some() {
                    self.pools_dirty = true;
                }
                if !self.pending_disk_unloaded_chunks.is_empty()
                    && self
                        .superseded_disk_unloaded
                        .insert((game.dim, coord.0, coord.1))
                {
                    self.pools_dirty = true;
                }
                self.reference_chunks.insert(coord, Arc::clone(live_chunk));
            }
        }
        if self.reference_chunks.len() != game.world.chunks.len() {
            self.reference_chunks
                .retain(|k, _| game.world.chunks.contains_key(k));
        }
        self.last_world_revision = game.world.revision;
        self.last_chunks_membership_rev = chunks_membership_rev;
        self.last_chunks_touch_cursor = game.world.chunks.touch_cursor();
        extracted
    }

    pub fn merge_chunk_deltas_into_back(
        &mut self,
        min_y: i32,
        deltas: Vec<BlockDeltaRecord>,
        swaps: Vec<SectionSwapDelta>,
        biome_deltas: Vec<BiomeDeltaRecord>,
        light_deltas: Vec<LightDeltaRecord>,
    ) {
        if deltas.is_empty()
            && swaps.is_empty()
            && biome_deltas.is_empty()
            && light_deltas.is_empty()
        {
            return;
        }
        let unpacked_back = if let Some(back) = self.frames.back()
            && matches!(back.world_deltas, WorldDeltasRef::Sealed { .. })
        {
            self.with_resolved_world_deltas(&back.world_deltas, |wd| wd.clone())
        } else {
            None
        };
        let Some(back) = self.frames.back_mut() else {
            return;
        };
        if let Some(unpacked) = unpacked_back {
            back.world_deltas = WorldDeltasRef::Inline(Box::new(unpacked));
        } else if matches!(back.world_deltas, WorldDeltasRef::None | WorldDeltasRef::Sealed { .. }) {
            back.world_deltas = WorldDeltasRef::Inline(Box::new(TickWorldDeltas::default()));
        }
        let WorldDeltasRef::Inline(wd) = &mut back.world_deltas else {
            return;
        };
        for swap in swaps {
            if let Some(existing) = wd
                .section_swaps
                .iter_mut()
                .find(|s| s.cx == swap.cx && s.cz == swap.cz && s.s_idx == swap.s_idx)
            {
                existing.new_section = swap.new_section;
            } else {
                let mut pre_frame_sec = (*swap.old_section).clone();
                let mut had_block_deltas = false;
                wd.block_deltas.retain(|d| {
                    let in_sec = (d.x >> 4) == swap.cx
                        && (d.z >> 4) == swap.cz
                        && ((d.y - min_y) >> 4) as usize == swap.s_idx;
                    if in_sec {
                        let b_idx = (((d.y & 15) << 8) | ((d.z & 15) << 4) | (d.x & 15)) as usize;
                        pre_frame_sec.set(b_idx, d.old_state);
                        had_block_deltas = true;
                        false
                    } else {
                        true
                    }
                });
                let old_section = if had_block_deltas {
                    Arc::new(pre_frame_sec)
                } else {
                    swap.old_section
                };
                wd.section_swaps.push(SectionSwapDelta {
                    cx: swap.cx,
                    cz: swap.cz,
                    s_idx: swap.s_idx,
                    old_section,
                    new_section: swap.new_section,
                });
            }
        }
        for d in deltas {
            let cx = d.x >> 4;
            let cz = d.z >> 4;
            let s_idx = ((d.y - min_y) >> 4) as usize;
            if let Some(swap) = wd
                .section_swaps
                .iter_mut()
                .find(|s| s.cx == cx && s.cz == cz && s.s_idx == s_idx)
            {
                let b_idx = (((d.y & 15) << 8) | ((d.z & 15) << 4) | (d.x & 15)) as usize;
                Arc::make_mut(&mut swap.new_section).set(b_idx, d.new_state);
            } else if let Some(existing) = wd
                .block_deltas
                .iter_mut()
                .find(|e| e.x == d.x && e.y == d.y && e.z == d.z)
            {
                existing.new_state = d.new_state;
            } else {
                wd.block_deltas.push(d);
            }
        }
        for b in biome_deltas {
            if let Some(existing) = wd
                .biome_deltas
                .iter_mut()
                .find(|s| s.cx == b.cx && s.cz == b.cz && s.s_idx == b.s_idx)
            {
                existing.new_biomes = b.new_biomes;
            } else {
                wd.biome_deltas.push(b);
            }
        }
        for l in light_deltas {
            if let Some(existing) = wd
                .light_deltas
                .iter_mut()
                .find(|s| s.cx == l.cx && s.cz == l.cz && s.s_idx == l.s_idx)
            {
                existing.new_light = l.new_light;
            } else {
                wd.light_deltas.push(l);
            }
        }
    }

    pub fn flush_pending_deltas_for_scrub_start(&mut self, game: &Game<'_>) {
        let chunks_membership_rev = game.world.chunks.membership_revision();
        let chunks_touch_cursor = game.world.chunks.touch_cursor();
        if self.reference_chunks.is_empty() {
            self.sync_reference_chunks(game, chunks_membership_rev);
            return;
        }
        if game.world.revision == self.last_world_revision
            && chunks_membership_rev == self.last_chunks_membership_rev
            && chunks_touch_cursor == self.last_chunks_touch_cursor
        {
            return;
        }
        let (deltas, swaps, biome_deltas, light_deltas) =
            self.extract_and_advance_chunk_deltas(game, chunks_membership_rev);
        if deltas.is_empty()
            && swaps.is_empty()
            && biome_deltas.is_empty()
            && light_deltas.is_empty()
        {
            return;
        }
        if self.frames.len() >= 2
            && let Some(back) = self.frames.back()
            && back.dim == game.dim
            && game.world.game_time <= back.game_time
        {
            self.merge_chunk_deltas_into_back(
                game.world.shape.min_y,
                deltas,
                swaps,
                biome_deltas,
                light_deltas,
            );
            return;
        }
        let Some(mut delta_frame) = self.frames.back().cloned() else {
            return;
        };
        delta_frame.game_time = game.world.game_time.max(delta_frame.game_time + 1);
        delta_frame.world_deltas = WorldDeltasRef::Inline(Box::new(TickWorldDeltas {
            block_deltas: deltas,
            section_swaps: swaps,
            biome_deltas,
            light_deltas,
        }));
        if let Some(m) = delta_frame.misc.as_deref_mut() {
            if !m.sounds.is_empty() {
                m.sounds = Box::new([]);
            }
            if m.is_empty() {
                delta_frame.misc = None;
            }
        }
        let max_ticks = scrub_max_history_ticks();
        self.maybe_incremental_spill(game, delta_frame.game_time);
        if self.frames.len() >= max_ticks
            && self.frames.front().is_some_and(|f| f.game_time > self.spilled_until_tick)
        {
            let batch = RRTL_SEGMENT_TICKS.min((max_ticks / 2).max(60));
            let _ = self.spill_frames_batch(game, batch, true);
        }
        let mut evicted_any = false;
        while self.frames.len() >= max_ticks {
            if let Some(evicted) = self.frames.pop_front() {
                evicted_any = true;
                self.evictions_since_gc = self.evictions_since_gc.saturating_add(1);
                if matches!(evicted.particles, ParticleFrameRef::Inline(_)) {
                    self.unsealed_inline_frames = self.unsealed_inline_frames.saturating_sub(1);
                }
            }
        }
        if evicted_any {
            self.prune_sealed_world_deltas();
            if self.evictions_since_gc >= 120 {
                self.gc_entity_pool();
            }
        }
        if matches!(delta_frame.particles, ParticleFrameRef::Inline(_)) {
            self.unsealed_inline_frames += 1;
        }
        let pushed_t = delta_frame.game_time;
        self.frames.push_back(delta_frame);
        if let Some(first_t) = self.frames.front().map(|f| f.game_time) {
            trim_client_continuity_before(first_t);
            let keep_after = self.time_range().map(|(dmin, _)| dmin).unwrap_or(first_t);
            self.unloaded_chunks.retain(|_, (t, _)| *t >= keep_after);
            self.pending_disk_unloaded_chunks
                .retain(|&(_, _, _, t, _)| t >= keep_after);
        }
        capture_client_continuity_tick(game, pushed_t);
        self.maybe_seal_client_segment();
    }

    pub fn prune_dim_snapshots_to_frames(&mut self, active_dim: Dim) {
        let dims: Vec<Dim> = self.dim_snapshot_ticks.keys().copied().collect();
        for dim in dims {
            if dim == active_dim {
                self.dim_snapshot_ticks.remove(&dim);
                continue;
            }
            if let Some(last_t) = self.find_last_dim_tick(dim) {
                self.dim_snapshot_ticks.insert(dim, last_t);
            } else {
                self.dim_snapshot_ticks.remove(&dim);
                self.dim_snapshots.remove(&dim);
                self.pending_disk_dim_snapshots.remove(&dim);
                self.pools_dirty = true;
            }
        }
    }

}
