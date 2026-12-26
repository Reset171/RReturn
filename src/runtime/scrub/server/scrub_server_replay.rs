use super::super::{Dim, Game};
use super::capture::{promote_world_block_entity_tickers, snapshot_stopwatches_elapsed};
use super::det_rng::*;
use super::rrtl::*;
use super::scrub::is_scrubbing;
use super::scrub_disk_store::{
    SCRUB_DISK_INDEX_REV, SCRUB_DISK_SERVER_MIN_TICK, SCRUB_DISK_WORLD_GEN,
    scrub_disk_get_server_chain, scrub_disk_has_server_unloaded, scrub_disk_is_open,
    scrub_disk_list_server_segs, scrub_disk_load_server_unloaded, scrub_disk_prefetch_server,
    scrub_disk_save_server_unloaded, scrub_disk_should_force_keyframe_per_seg,
    scrub_disk_spill_server_segment, scrub_disk_take_or_load_server_unloaded,
    scrub_disk_truncate_after,
};
use super::scrub_disk_types::DiskServerSegMeta;
use super::scrub_perf::*;
use super::scrub_server_diff::*;
use super::scrub_server_entity_cow::*;
use super::scrub_server_journal::*;
use super::scrub_server_types::*;
use super::snapshots::*;
use super::types::*;
use horizon_client::{
    chunk::Chunk,
    containers::BlockEntity,
    fast_hash::FxHashMap,
    gamerules::GameRules,
    items::ItemStack,
    raid::Raids,
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    world::{HealthRules, Weather},
    worldborder::WorldBorder,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::BlockPos,
    ticks::ChunkTicks,
};
use horizon_world::level::Ticks;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::Ordering,
    },
};


use super::scrub_server::*;

impl ServerScrubJournal {
    fn materialize_tick(&self, target_tick: i64) -> Option<Arc<TimelineSnapshot>> {
        if self.segments.is_empty() {
            return None;
        }
        let seg_idx = match self
            .segments
            .binary_search_by_key(&target_tick, |s| s.start_tick)
        {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) => i - 1,
        };
        let mut kf_idx = seg_idx;
        while kf_idx > 0 && !self.segments[kf_idx].is_keyframe {
            kf_idx -= 1;
        }
        let chain: Vec<&ServerSegment> = (kf_idx..=seg_idx).map(|i| &self.segments[i]).collect();
        self.materialize_from_segment_chain(&chain, target_tick)
    }

    pub fn materialize_tick_with_disk(
        &self,
        game: &Game<'_>,
        target_tick: i64,
    ) -> Option<Arc<TimelineSnapshot>> {
        let in_ram = self
            .segments
            .front()
            .is_some_and(|first| target_tick >= first.start_tick);
        if in_ram || self.disk_segments.is_empty() {
            if let Some(res) = self.materialize_tick(target_tick) {
                return Some(res);
            }
            if self.disk_segments.is_empty() {
                return None;
            }
        }
        let seg_idx = match self
            .disk_segments
            .binary_search_by_key(&target_tick, |s| s.min_tick)
        {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) => i - 1,
        };
        let mut kf_idx = seg_idx;
        while kf_idx > 0 && !self.disk_segments[kf_idx].is_keyframe {
            kf_idx -= 1;
        }
        let seg_ids: Vec<u64> = self.disk_segments[kf_idx..=seg_idx]
            .iter()
            .map(|m| m.seg_id)
            .collect();
        if kf_idx > 0 {
            let mut prev_kf = kf_idx - 1;
            while prev_kf > 0 && !self.disk_segments[prev_kf].is_keyframe {
                prev_kf -= 1;
            }
            let prev_ids: Vec<u64> = self.disk_segments[prev_kf..kf_idx]
                .iter()
                .map(|m| m.seg_id)
                .collect();
            scrub_disk_prefetch_server(&prev_ids);
        }
        let loaded = scrub_disk_get_server_chain(game, &seg_ids)?;
        let chain: Vec<&ServerSegment> = loaded.iter().map(|a| a.as_ref()).collect();
        self.materialize_from_segment_chain(&chain, target_tick)
    }

    fn materialize_from_segment_chain(
        &self,
        segs: &[&ServerSegment],
        target_tick: i64,
    ) -> Option<Arc<TimelineSnapshot>> {
        let kf_seg = *segs.first()?;
        let target_seg = *segs.last()?;
        if target_seg.ticks.is_empty() {
            return None;
        }
        let tick_idx = match target_seg
            .ticks
            .binary_search_by_key(&target_tick, |r| r.game_time)
        {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) => (i - 1).min(target_seg.ticks.len() - 1),
        };

        let mut reconstructed_chunks: HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>> = kf_seg
            .header_chunks
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect();
        let mut reconstructed_ticks: HashMap<
            Dim,
            HashMap<(i32, i32), Arc<(ChunkTicks, ChunkTicks)>>,
        > = kf_seg
            .header_chunk_ticks
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect();
        let mut reconstructed_bes: HashMap<Dim, HashMap<(i32, i32, i32), Arc<BlockEntity>>> =
            kf_seg
                .header_block_entities
                .iter()
                .map(|(&d, m)| (d, (**m).clone()))
                .collect();
        let mut reconstructed_raw: HashMap<Dim, HashMap<u32, Arc<Tag>>> = kf_seg
            .header_persist_raw
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect();
        let mut reconstructed_uuids: HashMap<Dim, HashMap<u32, [i32; 4]>> = kf_seg
            .header_persist_uuids
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect();
        let mut reconstructed_inhabited: HashMap<Dim, FxHashMap<(i32, i32), i64>> = kf_seg
            .header_inhabited
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect();

        let mut reconstructed_mobs: HashMap<Dim, FxHashMap<u32, Arc<super::super::Mob>>> =
            HashMap::new();
        let mut reconstructed_mob_order: HashMap<Dim, Vec<u32>> = HashMap::new();
        let mut reconstructed_dropped: HashMap<
            Dim,
            (
                HashMap<u32, (Arc<super::super::ItemEntity>, i64, bool)>,
                Vec<u32>,
            ),
        > = HashMap::new();
        let mut reconstructed_carts: HashMap<
            Dim,
            (
                HashMap<u32, (Arc<horizon_gameplay::minecarts::Minecart>, i64, bool)>,
                Vec<u32>,
            ),
        > = HashMap::new();
        for (&dim, list) in &kf_seg.header_mobs {
            let mut map = FxHashMap::default();
            let mut order = Vec::with_capacity(list.len());
            for m in list {
                order.push(m.id);
                map.insert(m.id, Arc::clone(m));
            }
            reconstructed_mobs.insert(dim, map);
            reconstructed_mob_order.insert(dim, order);
        }

        for (rel_idx, &s) in segs.iter().enumerate() {
            let end_ti = if rel_idx + 1 == segs.len() {
                tick_idx
            } else {
                s.ticks.len().saturating_sub(1)
            };
            let mut decoded_patches: HashMap<(usize, Dim), Vec<MobCompactPatch>> = HashMap::new();
            if let Some(blob) = &s.sealed_mob_patches
                && let Some(batches) = decode_mob_patch_batches_rrtl(blob)
            {
                for (t_idx, d_idx, list) in batches {
                    let ti = t_idx as usize;
                    if ti <= end_ti
                        && let Some(&dim) = s.dim_table.get(d_idx as usize)
                    {
                        decoded_patches.insert((ti, dim), list);
                    }
                }
            }
            for (ti, rec) in s.ticks[..=end_ti].iter().enumerate() {
                for (dim, lrec) in &rec.levels {
                    let c_map = reconstructed_chunks.entry(*dim).or_default();
                    for (pos, opt_chunk) in &lrec.chunk_changes {
                        match opt_chunk {
                            Some(c) => {
                                c_map.insert(*pos, Arc::clone(c));
                            }
                            None => {
                                c_map.remove(pos);
                            }
                        }
                    }
                    let t_map = reconstructed_ticks.entry(*dim).or_default();
                    for (pos, opt_t) in &lrec.chunk_tick_changes {
                        match opt_t {
                            Some(t) => {
                                t_map.insert(*pos, Arc::clone(t));
                            }
                            None => {
                                t_map.remove(pos);
                            }
                        }
                    }
                    let be_map = reconstructed_bes.entry(*dim).or_default();
                    for (pos, opt_be) in &lrec.be_changes {
                        match opt_be {
                            Some(be) => {
                                be_map.insert(*pos, Arc::clone(be));
                            }
                            None => {
                                be_map.remove(pos);
                            }
                        }
                    }
                    let raw_map = reconstructed_raw.entry(*dim).or_default();
                    for (id, opt_tag) in &lrec.persist_raw_changes {
                        match opt_tag {
                            Some(t) => {
                                raw_map.insert(*id, Arc::clone(t));
                            }
                            None => {
                                raw_map.remove(id);
                            }
                        }
                    }
                    let uuid_map = reconstructed_uuids.entry(*dim).or_default();
                    for &(id, opt_u) in &lrec.persist_uuid_changes {
                        match opt_u {
                            Some(u) => {
                                uuid_map.insert(id, u);
                            }
                            None => {
                                uuid_map.remove(&id);
                            }
                        }
                    }
                    let inh_map = reconstructed_inhabited.entry(*dim).or_default();
                    for &(k, opt_v) in &lrec.inhabited_changes {
                        match opt_v {
                            Some(v) => {
                                inh_map.insert(k, v);
                            }
                            None => {
                                inh_map.remove(&k);
                            }
                        }
                    }
                    let m_map = reconstructed_mobs.entry(*dim).or_default();
                    for (id, opt_m) in &lrec.mob_changes {
                        match opt_m {
                            Some(m) => {
                                m_map.insert(*id, Arc::clone(m));
                            }
                            None => {
                                m_map.remove(id);
                            }
                        }
                    }
                    if let Some(patches) = decoded_patches.get(&(ti, *dim)) {
                        for patch in patches {
                            if let Some(m_arc) = m_map.get_mut(&patch.id) {
                                patch.apply_to(Arc::make_mut(m_arc));
                            }
                        }
                    }
                    if let Some(ord) = &lrec.mob_order_changed {
                        reconstructed_mob_order.insert(*dim, (**ord).clone());
                    }
                    let d_entry = reconstructed_dropped.entry(*dim).or_default();
                    apply_dropped_delta(
                        lrec.dropped_is_full,
                        &lrec.dropped_changes,
                        lrec.dropped_order_changed.as_deref(),
                        &mut d_entry.0,
                        &mut d_entry.1,
                    );
                    let c_entry = reconstructed_carts.entry(*dim).or_default();
                    apply_carts_delta(
                        lrec.carts_is_full,
                        &lrec.carts_changes,
                        lrec.carts_order_changed.as_deref(),
                        &mut c_entry.0,
                        &mut c_entry.1,
                    );
                }
            }
        }

        let rec = &target_seg.ticks[tick_idx];
        let mut levels = HashMap::with_capacity(rec.levels.len());
        for (dim, lrec) in &rec.levels {
            let chunks = reconstructed_chunks.remove(dim).unwrap_or_default();
            let chunk_ticks: HashMap<(i32, i32), (ChunkTicks, ChunkTicks)> = reconstructed_ticks
                .remove(dim)
                .unwrap_or_default()
                .into_iter()
                .map(|(k, v)| (k, (*v).clone()))
                .collect();
            let block_entities: FxHashMap<(i32, i32, i32), BlockEntity> = reconstructed_bes
                .remove(dim)
                .unwrap_or_default()
                .into_iter()
                .map(|(k, v)| (k, (*v).clone()))
                .collect();
            let persist_raw: HashMap<u32, Tag> = reconstructed_raw
                .remove(dim)
                .unwrap_or_default()
                .into_iter()
                .map(|(k, v)| (k, (*v).clone()))
                .collect();
            let persist_uuids = reconstructed_uuids.remove(dim).unwrap_or_default();
            let inhabited = reconstructed_inhabited.remove(dim).unwrap_or_default();

            let mut mobs = horizon_client::join_seq::JoinList::default();
            let mut m_map = reconstructed_mobs.remove(dim).unwrap_or_default();
            let order = reconstructed_mob_order.remove(dim).unwrap_or_default();
            for id in order {
                if let Some(m_arc) = m_map.remove(&id) {
                    mobs.push((*m_arc).clone());
                }
            }
            for (_, m_arc) in m_map {
                mobs.push((*m_arc).clone());
            }

            let has_playing_jukebox = block_entities.values().any(|be| {
                matches!(be, horizon_client::containers::BlockEntity::Jukebox(j) if j.playing)
            });

            levels.insert(
                *dim,
                LevelSnapshot {
                    chunks: Arc::new(chunks),
                    chunks_touch_cursor: None,
                    block_entities: Arc::new(block_entities),
                    block_entity_ticker_order: (*lrec.be_ticker_order).clone(),
                    block_entity_asleep: (*lrec.be_asleep).clone(),
                    block_names: Arc::clone(&lrec.block_names),
                    be_attachments: (*lrec.be_attachments).clone(),
                    world_attachments: (*lrec.world_attachments).clone(),
                    chest_openers: (*lrec.chest_openers).clone(),
                    border: (*lrec.border).clone(),
                    shulker_anims: (*lrec.shulker_anims).clone(),
                    gateway_anims: (*lrec.gateway_anims).clone(),
                    fangs: Arc::clone(&lrec.fangs),
                    ominous_spawners: (*lrec.ominous_spawners).clone(),
                    portals_entities: (*lrec.portals_entities).clone(),
                    lectern_pulses: (*lrec.lectern_pulses).clone(),
                    lid_openers: (*lrec.lid_openers).clone(),
                    inhabited: Arc::new(inhabited),
                    end_clock: lrec.end_clock,
                    random: lrec.random.clone(),
                    forced_chunks: (*lrec.forced_chunks).clone(),
                    chunk_ticks: Arc::new(chunk_ticks),
                    random_tick_value: lrec.random_tick_value,
                    comparator_outputs: (*lrec.comparator_outputs).clone(),
                    torch_toggles: (*lrec.torch_toggles).clone(),
                    moving_pistons: (*lrec.moving_pistons).clone(),
                    piston_pushes: (*lrec.piston_pushes).clone(),
                    block_events: (*lrec.block_events).clone(),
                    hoppers: (*lrec.hoppers).clone(),
                    mobs: Arc::new(mobs),
                    dropped: {
                        if let Some((d_map, d_ord)) = reconstructed_dropped.remove(dim) {
                            materialize_dropped_from_map(&d_map, &d_ord, target_tick)
                        } else {
                            empty_dropped()
                        }
                    },
                    orbs: materialize_orbs(&lrec.orbs, lrec.orbs_age_delta),
                    projectiles: Arc::clone(&lrec.projectiles),
                    boats: Arc::clone(&lrec.boats),
                    carts: {
                        if let Some((c_map, c_ord)) = reconstructed_carts.remove(dim) {
                            materialize_carts_from_map(&c_map, &c_ord, target_tick)
                        } else {
                            empty_carts()
                        }
                    },
                    tnts: Arc::clone(&lrec.tnts),
                    falling: Arc::clone(&lrec.falling),
                    paintings: Arc::clone(&lrec.paintings),
                    item_frames: Arc::clone(&lrec.item_frames),
                    armor_stands: Arc::clone(&lrec.armor_stands),
                    cushions: materialize_cushions(&lrec.cushions, lrec.cushions_check_delta),
                    others: Arc::clone(&lrec.others),
                    crystals: Arc::clone(&lrec.crystals),
                    join_stamps: [None; 13],
                    has_playing_jukebox,
                    dragon: lrec.dragon.as_deref().cloned(),
                    tridents: (*lrec.tridents).clone(),
                    rockets: (*lrec.rockets).clone(),
                    breath_clouds: (*lrec.breath_clouds).clone(),
                    thrown_potions: (*lrec.thrown_potions).clone(),
                    knot_ids: (*lrec.knot_ids).clone(),
                    persist_uuids,
                    persist_raw,
                    persist_passenger_slots: (*lrec.persist_passenger_slots).clone(),
                    raids_dat: None,
                    raids_mem: lrec.raids_mem.as_deref().cloned(),
                    raid_runtime: (*lrec.raid_runtime).clone(),
                    last_hurt_by_player: (*lrec.last_hurt_by_player).clone(),
                    love_cause: (*lrec.love_cause).clone(),
                    died: (*lrec.died).clone(),
                },
            );
        }

        let guests: HashMap<u128, GuestSnapshot> = rec
            .guests
            .iter()
            .map(|g| (g.uuid, g.to_guest_snapshot(rec.game_time)))
            .collect();

        let live_scrub_policy = with_state(|st| st.scrub_policy);
        Some(Arc::new(TimelineSnapshot {
            anchor_ids: (*rec.anchor_ids).clone(),
            policy: live_scrub_policy,
            game_time: rec.game_time,
            day_time: rec.day_time,
            weather: rec.weather,
            health_rules: rec.health_rules,
            rules: Arc::clone(&rec.rules),
            border: (*rec.border).clone(),
            bossbars: (*rec.bossbars).clone(),
            sculk_tracker: rec.sculk_tracker,
            sculk_darkness: rec.sculk_darkness,
            dragon_fight_dat: None,
            fight_tag: (*rec.fight_tag).clone(),
            trader_dat: None,
            trader_tag: (*rec.trader_tag).clone(),
            rand_sequences: Arc::clone(&rec.rand_sequences),
            region_files: HashSet::new(),
            difficulty: rec.difficulty,
            difficulty_locked: rec.difficulty_locked,
            clock_rate: rec.clock_rate,
            clock_frozen: rec.clock_frozen,
            time_rate: rec.time_rate,
            time_partial: rec.time_partial,
            time_paused: rec.time_paused,
            command_clocks: (*rec.command_clocks).clone(),
            world_spawn: rec.world_spawn,
            world_spawn_angle: rec.world_spawn_angle,
            next_entity: rec.next_entity,
            ticked_entities_through: rec.ticked_entities_through,
            ordered_state: (*rec.ordered_state).clone(),
            cat_tick: rec.cat_tick,
            phantom_tick: rec.phantom_tick,
            patrol_next_tick: rec.patrol_next_tick,
            trader_tick_delay: rec.trader_tick_delay,
            trader_dirty: rec.trader_dirty,
            village_siege: rec.village_siege,
            player_extra: (*rec.player_extra).clone(),
            shoulder_time: (*rec.shoulder_time).clone(),
            fangs: Arc::clone(&rec.fangs),
            ominous_spawners: (*rec.ominous_spawners).clone(),
            portals_entities: (*rec.portals_entities).clone(),
            end_gateway_cooldowns: (*rec.end_gateway_cooldowns).clone(),
            lectern_pulses: (*rec.lectern_pulses).clone(),
            player_beds: (*rec.player_beds).clone(),
            sleep_seen: rec.sleep_seen,
            lead_killers: (*rec.lead_killers).clone(),
            lid_openers: (*rec.lid_openers).clone(),
            entity_attachments: (*rec.entity_attachments).clone(),
            player_attachments: (*rec.player_attachments).clone(),
            guest_attachments: (*rec.guest_attachments).clone(),
            scheduled_events: (*rec.scheduled_events).clone(),
            scoreboard: Arc::clone(&rec.scoreboard),
            command_storage: Some(Arc::clone(&rec.command_storage)),
            stopwatches_elapsed: Some((*rec.stopwatches_elapsed).clone()),
            sound_seed_state: None,
            det_rng_uniquifier: rec.det_rng_uniquifier,
            tnt_seq: Arc::clone(&rec.tnt_seq),
            cmd_post_effects: (*rec.cmd_post_effects).clone(),
            guests,
            offline_player_data: empty_offline_files_arc(),
            levels,
            mob_players: (*rec.mob_players).clone(),
            disk_restored: true,
            disk_unload_epoch: 0,
            disk_mutation_epoch: 0,
            client_using: rec.client_using,
            client_use_duration: rec.client_use_duration,
            client_use_ticks_set: false,
            client_crossbow_sounds: rec.client_crossbow_sounds,
            custom_states: api_get_scrub_custom_frame(rec.game_time),
        }))
    }

    pub fn truncate_after_inner(&mut self, max_tick: i64) {
        let mut truncated_any = false;
        let mut partially_truncated_id: Option<u64> = None;
        while let Some(back) = self.segments.back_mut() {
            if back.start_tick > max_tick {
                let removed = self.segments.pop_back().unwrap();
                self.total_ticks = self.total_ticks.saturating_sub(removed.ticks.len());
                truncated_any = true;
            } else {
                let before = back.ticks.len();
                back.ticks.retain(|r| r.game_time <= max_tick);
                let dropped = before - back.ticks.len();
                self.total_ticks = self.total_ticks.saturating_sub(dropped);
                if dropped > 0 {
                    truncated_any = true;
                    partially_truncated_id = Some(back.seg_id);
                }
                if back.ticks.is_empty() {
                    self.segments.pop_back();
                } else {
                    back.end_tick = back.ticks.last().unwrap().game_time;
                }
                break;
            }
        }
        if truncated_any {
            let _ = rrtl_begin_branch(max_tick);
        }
        self.force_new_keyframe_segment = true;
        self.segs_since_keyframe = 0;
        self.seal_known_mobs.clear();
        self.unloaded.truncate_after(max_tick);
        if self.pending_disk_unloaded {
            self.pending_disk_unloaded_max_tick = Some(
                self.pending_disk_unloaded_max_tick
                    .map_or(max_tick, |m| m.min(max_tick)),
            );
        }
        scrub_disk_truncate_after(max_tick);
        self.sync_disk_segs_if_changed();
        let disk_segs = &self.disk_segments;
        let ram_segs = &self.segments;
        self.spilled_seg_ids.retain(|id| {
            Some(*id) != partially_truncated_id
                && (ram_segs.iter().any(|s| s.seg_id == *id)
                    || disk_segs.iter().any(|s| s.seg_id == *id))
        });
        self.cow_prev = CowGlobalPrev::default();
        self.last_recorded_tick = self
            .segments
            .back()
            .map(|s| s.end_tick)
            .or_else(|| self.disk_segments.last().map(|s| s.max_tick));
        self.update_rrtl_stats_and_spill();
        horizon_threads::release_free_memory();
    }

    pub fn ram_time_range(&self) -> Option<(i64, i64)> {
        let first = self.segments.front()?.start_tick;
        let last = self.segments.back()?.end_tick;
        Some((first, last))
    }

    pub fn disk_time_range(&self) -> Option<(i64, i64)> {
        let atomic_min = SCRUB_DISK_SERVER_MIN_TICK.load(Ordering::Acquire);
        if atomic_min == i64::MAX || self.disk_segments.is_empty() {
            return None;
        }
        let first = self.disk_segments.first()?.min_tick.max(atomic_min);
        let last = self.disk_segments.last()?.max_tick;
        (first <= last).then_some((first, last))
    }

    pub fn time_range(&self) -> Option<(i64, i64)> {
        match (self.disk_time_range(), self.ram_time_range()) {
            (Some((dmin, dmax)), Some((rmin, rmax))) => Some((dmin.min(rmin), dmax.max(rmax))),
            (Some(d), None) => Some(d),
            (None, Some(r)) => Some(r),
            (None, None) => None,
        }
    }

    pub fn clear_inner(&mut self) {
        self.segments.clear();
        self.total_ticks = 0;
        self.next_seg_id = 1;
        self.segs_since_keyframe = 0;
        self.force_new_keyframe_segment = true;
        self.seal_known_mobs.clear();
        self.last_recorded_tick = None;
        self.cow_prev = CowGlobalPrev::default();
        self.unloaded.clear();
        self.unloaded_saved_rev = self.unloaded.dirty_rev;
        self.pending_disk_unloaded = false;
        self.pending_disk_unloaded_min_tick = None;
        self.pending_disk_unloaded_max_tick = None;
        self.last_unloaded_save_tick = i64::MIN;
        self.disk_world_gen = 0;
        self.disk_index_rev = 0;
        self.disk_segments.clear();
        self.spilled_seg_ids.clear();
        rrtl_clear_all();
        horizon_threads::release_free_memory();
    }

    pub fn ensure_disk_unloaded_loaded(&mut self, game: &Game<'_>) {
        if !self.pending_disk_unloaded {
            return;
        }
        self.pending_disk_unloaded = false;
        let mn = self.pending_disk_unloaded_min_tick.take();
        let mx = self.pending_disk_unloaded_max_tick.take();
        let had_live_dirty = self.unloaded.dirty_rev != self.unloaded_saved_rev;
        if let Some(mut disk_u) = scrub_disk_take_or_load_server_unloaded(game) {
            if let Some(max_t) = mx {
                disk_u.truncate_after(max_t);
            }
            if let Some(min_t) = mn {
                disk_u.evict_before(min_t);
            }
            self.unloaded.merge_from_disk(disk_u);
            if !had_live_dirty {
                self.unloaded_saved_rev = self.unloaded.dirty_rev;
            }
        }
    }
}
