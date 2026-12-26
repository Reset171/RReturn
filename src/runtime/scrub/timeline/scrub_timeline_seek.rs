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
    pub fn find_frame_pair(
        &self,
        target_time: f64,
    ) -> Option<(&TickHistoryFrame, &TickHistoryFrame, f32)> {
        if self.frames.is_empty() {
            return None;
        }
        if self.frames.len() == 1 {
            let f = &self.frames[0];
            return Some((f, f, 0.0));
        }

        let target_tick = target_time.floor() as i64;
        let first_tick = self.frames.front()?.game_time;
        let last_tick = self.frames.back()?.game_time;

        if target_tick <= first_tick {
            let f = self.frames.front()?;
            return Some((f, f, 0.0));
        }
        if target_tick >= last_tick {
            let f = self.frames.back()?;
            return Some((f, f, 1.0));
        }

        let idx = match self
            .frames
            .binary_search_by_key(&target_tick, |f| f.game_time)
        {
            Ok(i) => i,
            Err(i) => {
                if i == 0 {
                    0
                } else {
                    i - 1
                }
            }
        };

        let next_idx = (idx + 1).min(self.frames.len() - 1);
        let left = &self.frames[idx];
        let right = &self.frames[next_idx];

        let tick_delta = right.game_time - left.game_time;
        let alpha = if tick_delta <= 0 {
            0.0
        } else {
            let progress = (target_time - left.game_time as f64) / (tick_delta as f64);
            (progress as f32).clamp(0.0, 1.0)
        };

        Some((left, right, alpha))
    }

    pub fn find_frame_window(
        &self,
        target_time: f64,
    ) -> Option<(
        &TickHistoryFrame,
        &TickHistoryFrame,
        &TickHistoryFrame,
        &TickHistoryFrame,
        f32,
    )> {
        if self.frames.is_empty() {
            return None;
        }
        if self.frames.len() == 1 {
            let f = &self.frames[0];
            return Some((f, f, f, f, 0.0));
        }

        let target_tick = target_time.floor() as i64;
        let first_tick = self.frames.front()?.game_time;
        let last_tick = self.frames.back()?.game_time;

        if target_tick <= first_tick {
            let f = self.frames.front()?;
            return Some((f, f, f, f, 0.0));
        }
        if target_tick >= last_tick {
            let f = self.frames.back()?;
            return Some((f, f, f, f, 1.0));
        }

        let idx = match self
            .frames
            .binary_search_by_key(&target_tick, |f| f.game_time)
        {
            Ok(i) => i,
            Err(i) => {
                if i == 0 {
                    0
                } else {
                    i - 1
                }
            }
        };

        let next_idx = (idx + 1).min(self.frames.len() - 1);
        let left = &self.frames[idx];
        let right = &self.frames[next_idx];

        let prev = if idx > 0 {
            let cand = &self.frames[idx - 1];
            if cand.dim == left.dim && left.game_time - cand.game_time <= 2 {
                cand
            } else {
                left
            }
        } else {
            left
        };
        let next = if next_idx + 1 < self.frames.len() {
            let cand = &self.frames[next_idx + 1];
            if cand.dim == right.dim && cand.game_time - right.game_time <= 2 {
                cand
            } else {
                right
            }
        } else {
            right
        };

        let tick_delta = right.game_time - left.game_time;
        let alpha = if tick_delta <= 0 {
            0.0
        } else {
            let progress = (target_time - left.game_time as f64) / (tick_delta as f64);
            (progress as f32).clamp(0.0, 1.0)
        };

        Some((prev, left, right, next, alpha))
    }

    pub fn lookup_disk_continuity(&self, tick: i64) -> Option<ClientContinuityTick> {
        let seg = self
            .disk_client_segs
            .iter()
            .find(|s| s.min_tick <= tick && tick <= s.max_tick)?;
        let decoded = scrub_disk_get_client_decoded(seg.seg_id)?;
        let idx = decoded
            .continuity
            .binary_search_by_key(&tick, |c| c.game_time)
            .ok()?;
        Some(decoded.continuity[idx].clone())
    }

    fn nearest_ram_frame(&self, target_tick: i64) -> Option<&TickHistoryFrame> {
        if self.frames.is_empty() {
            return None;
        }
        match self.frames.binary_search_by_key(&target_tick, |f| f.game_time) {
            Ok(i) => self.frames.get(i),
            Err(0) => self.frames.front(),
            Err(i) if i >= self.frames.len() => self.frames.back(),
            Err(i) => {
                let a = &self.frames[i - 1];
                let b = &self.frames[i];
                if (target_tick - a.game_time).abs() <= (b.game_time - target_tick).abs() {
                    Some(a)
                } else {
                    Some(b)
                }
            }
        }
    }

    pub fn hud_context_for_tick(&self, target_tick: i64) -> Option<(UiScreenKind, bool, bool)> {
        let extract = |f: &TickHistoryFrame| {
            let ui = &f.rare.ui;
            (
                ui.screen,
                ui.container.is_some()
                    || ui.ender_open.is_some()
                    || ui.craft_table.is_some(),
                ui.station.is_some(),
            )
        };
        let ram_first = self.frames.front().map(|f| f.game_time);
        if let Some(rf) = ram_first
            && target_tick >= rf
            && let Some(f) = self.nearest_ram_frame(target_tick)
        {
            return Some(extract(f));
        }
        if !self.disk_client_segs.is_empty() {
            let seg = self
                .disk_client_segs
                .iter()
                .find(|s| s.min_tick <= target_tick && target_tick <= s.max_tick);
            if let Some(s) = seg
                && let Some(decoded) = scrub_disk_get_client_decoded(s.seg_id)
                && !decoded.frames.is_empty()
            {
                let idx = match decoded.frames.binary_search_by_key(&target_tick, |f| f.game_time) {
                    Ok(i) => i,
                    Err(0) => 0,
                    Err(i) if i >= decoded.frames.len() => decoded.frames.len() - 1,
                    Err(i) => {
                        if (target_tick - decoded.frames[i - 1].game_time).abs()
                            <= (decoded.frames[i].game_time - target_tick).abs()
                        {
                            i - 1
                        } else {
                            i
                        }
                    }
                };
                return Some(extract(&decoded.frames[idx]));
            }
        }
        self.nearest_ram_frame(target_tick).map(extract)
    }

    pub fn find_frame_clone(&self, target_tick: i64) -> Option<TickHistoryFrame> {
        let ram_first = self.frames.front().map(|f| f.game_time);
        if let Some(rf) = ram_first
            && target_tick >= rf
            && !self.frames.is_empty()
        {
            return self.nearest_ram_frame(target_tick).cloned();
        }
        if !self.disk_client_segs.is_empty() {
            let seg = self
                .disk_client_segs
                .iter()
                .find(|s| s.min_tick <= target_tick && target_tick <= s.max_tick)
                .or_else(|| {
                    self.disk_client_segs.iter().min_by_key(|s| {
                        if target_tick < s.min_tick {
                            s.min_tick - target_tick
                        } else {
                            target_tick - s.max_tick
                        }
                    })
                });
            if let Some(s) = seg
                && let Some(decoded) = scrub_disk_get_client_decoded(s.seg_id)
                && !decoded.frames.is_empty()
            {
                let idx = match decoded.frames.binary_search_by_key(&target_tick, |f| f.game_time) {
                    Ok(i) => i,
                    Err(0) => 0,
                    Err(i) if i >= decoded.frames.len() => decoded.frames.len() - 1,
                    Err(i) => {
                        if (target_tick - decoded.frames[i - 1].game_time).abs()
                            <= (decoded.frames[i].game_time - target_tick).abs()
                        {
                            i - 1
                        } else {
                            i
                        }
                    }
                };
                return Some(decoded.frames[idx].clone());
            }
        }
        self.nearest_ram_frame(target_tick).cloned()
    }

    pub fn find_last_dim_tick(&self, target_dim: Dim) -> Option<i64> {
        if let Some(t) = self
            .frames
            .iter()
            .rev()
            .find(|f| f.dim == target_dim)
            .map(|f| f.game_time)
        {
            return Some(t);
        }
        for s in self.disk_client_segs.iter().rev() {
            if let Some(decoded) = scrub_disk_get_client_decoded(s.seg_id)
                && let Some(t) = decoded
                    .frames
                    .iter()
                    .rev()
                    .find(|f| f.dim == target_dim)
                    .map(|f| f.game_time)
            {
                return Some(t);
            }
        }
        None
    }

    pub fn visit_deltas_backward(
        &self,
        from_tick_inclusive: i64,
        to_tick_exclusive: i64,
        dim_filter: Option<Dim>,
        mut f: impl FnMut(
            i64,
            Dim,
            &[BlockDeltaRecord],
            &[SectionSwapDelta],
            &[BiomeDeltaRecord],
            &[LightDeltaRecord],
        ),
    ) {
        let ram_first = self.frames.front().map(|fr| fr.game_time).unwrap_or(i64::MAX);
        let end_idx = self.frames.partition_point(|fr| fr.game_time <= from_tick_inclusive);
        for idx in (0..end_idx).rev() {
            let frame = &self.frames[idx];
            if frame.game_time <= to_tick_exclusive {
                break;
            }
            if dim_filter.is_none_or(|d| d == frame.dim)
                && frame.has_world_deltas()
            {
                self.with_resolved_world_deltas(&frame.world_deltas, |wd| {
                    f(
                        frame.game_time,
                        frame.dim,
                        &wd.block_deltas,
                        &wd.section_swaps,
                        &wd.biome_deltas,
                        &wd.light_deltas,
                    );
                });
            }
        }
        let disk_max_allowed = from_tick_inclusive.min(ram_first.saturating_sub(1));
        if to_tick_exclusive < disk_max_allowed {
            let warm_ids: Vec<u64> = self
                .disk_client_segs
                .iter()
                .rev()
                .filter(|seg| {
                    seg.has_world_deltas
                        && seg.max_tick > to_tick_exclusive
                        && seg.min_tick <= disk_max_allowed
                })
                .map(|seg| seg.seg_id)
                .collect();
            scrub_disk_warm_client_blocks(&warm_ids);
            for sid in warm_ids {
                if let Some(blocks) = scrub_disk_get_client_blocks(sid) {
                    for tb in blocks.ticks.iter().rev() {
                        if tb.game_time <= to_tick_exclusive {
                            break;
                        }
                        if tb.game_time > disk_max_allowed {
                            continue;
                        }
                        if tb.block_deltas.is_empty()
                            && tb.section_swaps.is_empty()
                            && tb.biome_deltas.is_empty()
                            && tb.light_deltas.is_empty()
                        {
                            continue;
                        }
                        let d = Dim::from_id(&tb.dim);
                        if dim_filter.is_some_and(|want| want != d) {
                            continue;
                        }
                        let (bd, ss, bm, ld) = disk_blocks_to_live(tb);
                        f(tb.game_time, d, &bd, &ss, &bm, &ld);
                    }
                }
            }
        }
    }

    pub fn visit_deltas_forward(
        &self,
        from_tick_exclusive: i64,
        to_tick_inclusive: i64,
        dim_filter: Option<Dim>,
        mut f: impl FnMut(
            i64,
            Dim,
            &[BlockDeltaRecord],
            &[SectionSwapDelta],
            &[BiomeDeltaRecord],
            &[LightDeltaRecord],
        ),
    ) {
        let ram_first = self.frames.front().map(|fr| fr.game_time).unwrap_or(i64::MAX);
        if from_tick_exclusive < ram_first.saturating_sub(1) {
            let disk_max_allowed = to_tick_inclusive.min(ram_first.saturating_sub(1));
            let warm_ids: Vec<u64> = self
                .disk_client_segs
                .iter()
                .filter(|seg| {
                    seg.has_world_deltas
                        && seg.max_tick > from_tick_exclusive
                        && seg.min_tick <= disk_max_allowed
                })
                .map(|seg| seg.seg_id)
                .collect();
            scrub_disk_warm_client_blocks(&warm_ids);
            for sid in warm_ids {
                if let Some(blocks) = scrub_disk_get_client_blocks(sid) {
                    for tb in &blocks.ticks {
                        if tb.game_time > disk_max_allowed {
                            break;
                        }
                        if tb.game_time <= from_tick_exclusive {
                            continue;
                        }
                        if tb.block_deltas.is_empty()
                            && tb.section_swaps.is_empty()
                            && tb.biome_deltas.is_empty()
                            && tb.light_deltas.is_empty()
                        {
                            continue;
                        }
                        let d = Dim::from_id(&tb.dim);
                        if dim_filter.is_some_and(|want| want != d) {
                            continue;
                        }
                        let (bd, ss, bm, ld) = disk_blocks_to_live(tb);
                        f(tb.game_time, d, &bd, &ss, &bm, &ld);
                    }
                }
            }
        }
        let start_idx = self.frames.partition_point(|fr| fr.game_time <= from_tick_exclusive);
        for frame in self.frames.iter().skip(start_idx) {
            if frame.game_time > to_tick_inclusive {
                break;
            }
            if dim_filter.is_none_or(|d| d == frame.dim)
                && frame.has_world_deltas()
            {
                self.with_resolved_world_deltas(&frame.world_deltas, |wd| {
                    f(
                        frame.game_time,
                        frame.dim,
                        &wd.block_deltas,
                        &wd.section_swaps,
                        &wd.biome_deltas,
                        &wd.light_deltas,
                    );
                });
            }
        }
    }

    pub fn collect_sound_records_in_range(
        &self,
        min_tick: i64,
        max_tick: i64,
        out: &mut Vec<((i64, usize), SoundRecord)>,
    ) {
        let ram_first = self.frames.front().map(|fr| fr.game_time).unwrap_or(i64::MAX);
        if min_tick < ram_first {
            let disk_max = max_tick.min(ram_first.saturating_sub(1));
            for seg in &self.disk_client_segs {
                if !seg.has_sounds || seg.max_tick < min_tick || seg.min_tick > disk_max {
                    continue;
                }
                if let Some(decoded) = scrub_disk_get_client_decoded(seg.seg_id) {
                    let start = decoded
                        .frames
                        .partition_point(|f| f.game_time < min_tick);
                    for frame in decoded.frames.iter().skip(start) {
                        if frame.game_time > disk_max {
                            break;
                        }
                        let sounds = frame.sounds();
                        if sounds.is_empty() {
                            continue;
                        }
                        for (s_idx, rec) in sounds.iter().enumerate() {
                            if !rec.identifier.starts_with("minecraft:music.") {
                                out.push(((frame.game_time, s_idx), rec.clone()));
                            }
                        }
                    }
                }
            }
        }
        let start_idx = self.frames.partition_point(|f| f.game_time < min_tick);
        for frame in self.frames.iter().skip(start_idx) {
            if frame.game_time > max_tick {
                break;
            }
            let sounds = frame.sounds();
            if sounds.is_empty() {
                continue;
            }
            for (s_idx, rec) in sounds.iter().enumerate() {
                if !rec.identifier.starts_with("minecraft:music.") {
                    out.push(((frame.game_time, s_idx), rec.clone()));
                }
            }
        }
    }

    pub fn with_frame_window_resolved<R>(
        &self,
        target_time: f64,
        f: impl FnOnce(
            &TickHistoryFrame,
            &TickHistoryFrame,
            &TickHistoryFrame,
            &TickHistoryFrame,
            f32,
        ) -> Option<R>,
    ) -> Option<R> {
        let ram_first = self.frames.front().map(|fr| fr.game_time);
        let disk_limit = ram_first.unwrap_or(i64::MAX);
        let disk_count = self
            .disk_client_segs
            .partition_point(|s| s.min_tick < disk_limit);
        let disk_segs = &self.disk_client_segs[..disk_count];

        if disk_segs.is_empty() {
            let (p, l, r, n, a) = self.find_frame_window(target_time)?;
            return f(p, l, r, n, a);
        }

        let target_tick = target_time.floor() as i64;
        if let Some(rf) = ram_first
            && target_tick >= rf
            && !self.frames.is_empty()
        {
            if let Some(last_disk) = disk_segs.last()
                && target_tick - rf <= 160
            {
                scrub_disk_prefetch_client(&[last_disk.seg_id]);
            }
            if self.frames.len() == 1 {
                let single = &self.frames[0];
                let prev_seg = disk_segs
                    .last()
                    .and_then(|s| scrub_disk_get_client_decoded(s.seg_id));
                let prev = prev_seg
                    .as_ref()
                    .and_then(|seg| seg.frames.iter().rev().find(|fr| fr.game_time < rf))
                    .filter(|cand| cand.dim == single.dim && single.game_time - cand.game_time <= 2)
                    .unwrap_or(single);
                return f(prev, single, single, single, 0.0);
            }
            let last_tick = self.frames.back()?.game_time;
            if target_tick >= last_tick {
                let l = self.frames.back()?;
                let prev = self
                    .frames
                    .get(self.frames.len().saturating_sub(2))
                    .filter(|cand| cand.dim == l.dim && l.game_time - cand.game_time <= 2)
                    .unwrap_or(l);
                return f(prev, l, l, l, 1.0);
            }
            let idx = match self
                .frames
                .binary_search_by_key(&target_tick, |fr| fr.game_time)
            {
                Ok(i) => i,
                Err(i) => i.saturating_sub(1),
            };
            let next_idx = (idx + 1).min(self.frames.len() - 1);
            let left = &self.frames[idx];
            let right = &self.frames[next_idx];
            let prev_seg = if idx == 0 {
                disk_segs
                    .last()
                    .and_then(|s| scrub_disk_get_client_decoded(s.seg_id))
            } else {
                None
            };
            let prev = if idx > 0 {
                let cand = &self.frames[idx - 1];
                if cand.dim == left.dim && left.game_time - cand.game_time <= 2 {
                    cand
                } else {
                    left
                }
            } else if let Some(cand) = prev_seg
                .as_ref()
                .and_then(|seg| seg.frames.iter().rev().find(|fr| fr.game_time < rf))
            {
                if cand.dim == left.dim && left.game_time - cand.game_time <= 2 {
                    cand
                } else {
                    left
                }
            } else {
                left
            };
            let next = if next_idx + 1 < self.frames.len() {
                let cand = &self.frames[next_idx + 1];
                if cand.dim == right.dim && cand.game_time - right.game_time <= 2 {
                    cand
                } else {
                    right
                }
            } else {
                right
            };
            let tick_delta = right.game_time - left.game_time;
            let alpha = if tick_delta <= 0 {
                0.0
            } else {
                ((target_time - left.game_time as f64) / tick_delta as f64) as f32
            }
            .clamp(0.0, 1.0);
            return f(prev, left, right, next, alpha);
        }

        let seg_pos = disk_segs
            .partition_point(|s| s.min_tick <= target_tick)
            .saturating_sub(1);
        let mut pf_ids = [0u64; 2];
        let mut pf_len = 0usize;
        if seg_pos > 0 {
            pf_ids[pf_len] = disk_segs[seg_pos - 1].seg_id;
            pf_len += 1;
        }
        if seg_pos + 1 < disk_segs.len() {
            pf_ids[pf_len] = disk_segs[seg_pos + 1].seg_id;
            pf_len += 1;
        }
        if pf_len > 0 {
            scrub_disk_prefetch_client(&pf_ids[..pf_len]);
        }
        let Some(cur_seg) = scrub_disk_get_client_decoded(disk_segs[seg_pos].seg_id) else {
            let (p, l, r, n, a) = self.find_frame_window(target_time)?;
            return f(p, l, r, n, a);
        };
        let valid_len = cur_seg
            .frames
            .partition_point(|fr| fr.game_time < disk_limit);
        let slice = &cur_seg.frames[..valid_len];
        if slice.is_empty() {
            let (p, l, r, n, a) = self.find_frame_window(target_time)?;
            return f(p, l, r, n, a);
        }
        if target_tick <= slice[0].game_time && seg_pos == 0 {
            let fr = &slice[0];
            return f(fr, fr, fr, fr, 0.0);
        }
        let idx = match slice.binary_search_by_key(&target_tick, |fr| fr.game_time) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let left = &slice[idx];
        let prev_seg_arc = if idx == 0 && seg_pos > 0 {
            scrub_disk_get_client_decoded(disk_segs[seg_pos - 1].seg_id)
        } else {
            None
        };
        let prev = if idx > 0 {
            let cand = &slice[idx - 1];
            if cand.dim == left.dim && left.game_time - cand.game_time <= 2 {
                cand
            } else {
                left
            }
        } else if let Some(cand) = prev_seg_arc
            .as_ref()
            .and_then(|s| s.frames.iter().rev().find(|fr| fr.game_time < left.game_time))
        {
            if cand.dim == left.dim && left.game_time - cand.game_time <= 2 {
                cand
            } else {
                left
            }
        } else {
            left
        };

        let next_seg_arc = if idx + 2 >= slice.len() && seg_pos + 1 < disk_segs.len() {
            scrub_disk_get_client_decoded(disk_segs[seg_pos + 1].seg_id)
        } else {
            None
        };
        let next_seg_slice: &[TickHistoryFrame] = match next_seg_arc.as_ref() {
            Some(ns) => {
                let nl = ns.frames.partition_point(|fr| fr.game_time < disk_limit);
                &ns.frames[..nl]
            }
            None => &[],
        };
        let get_after = |delta: usize| -> Option<&TickHistoryFrame> {
            let off = idx + delta;
            if off < slice.len() {
                Some(&slice[off])
            } else {
                let rem = off - slice.len();
                if rem < next_seg_slice.len() {
                    Some(&next_seg_slice[rem])
                } else {
                    self.frames.get(rem - next_seg_slice.len())
                }
            }
        };
        let right_opt = get_after(1);
        let right = right_opt.unwrap_or(left);
        let next = get_after(2)
            .filter(|cand| cand.dim == right.dim && cand.game_time - right.game_time <= 2)
            .unwrap_or(right);

        let tick_delta = right.game_time - left.game_time;
        let alpha = if right_opt.is_none() {
            if seg_pos + 1 == disk_segs.len()
                && self.frames.is_empty()
                && target_tick >= left.game_time
            {
                1.0
            } else {
                0.0
            }
        } else if tick_delta <= 0 {
            0.0
        } else {
            ((target_time - left.game_time as f64) / tick_delta as f64) as f32
        }
        .clamp(0.0, 1.0);
        f(prev, left, right, next, alpha)
    }
}
