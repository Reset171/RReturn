use super::super::{Dim, Game};
use super::capture::{promote_world_block_entity_tickers, snapshot_stopwatches_elapsed};
use super::det_rng::*;
use super::det_tnt_rng::capture_tnt_seq_snapshot;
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


pub struct ServerScrubJournal {
    segments: VecDeque<ServerSegment>,
    total_ticks: usize,
    max_ticks: usize,
    next_seg_id: u64,
    segs_since_keyframe: usize,
    force_new_keyframe_segment: bool,
    seal_known_mobs: HashMap<Dim, HashSet<u32>>,
    seal_world_chunks: HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>>,
    last_recorded_tick: Option<i64>,
    cow_prev: CowGlobalPrev,
    pub unloaded: UnloadedChunkJournal,
    unloaded_saved_rev: u64,
    pub pending_disk_unloaded: bool,
    pub pending_disk_unloaded_min_tick: Option<i64>,
    pub pending_disk_unloaded_max_tick: Option<i64>,
    last_unloaded_save_tick: i64,
    disk_world_gen: u64,
    disk_index_rev: u64,
    disk_segments: Vec<DiskServerSegMeta>,
    spilled_seg_ids: HashSet<u64>,
}

impl Default for ServerScrubJournal {
    fn default() -> Self {
        Self {
            segments: VecDeque::with_capacity(240),
            total_ticks: 0,
            max_ticks: MAX_SERVER_SCRUB_TICKS,
            next_seg_id: 1,
            segs_since_keyframe: 0,
            force_new_keyframe_segment: true,
            seal_known_mobs: HashMap::new(),
            seal_world_chunks: HashMap::new(),
            last_recorded_tick: None,
            cow_prev: CowGlobalPrev::default(),
            unloaded: UnloadedChunkJournal::default(),
            unloaded_saved_rev: 0,
            pending_disk_unloaded: false,
            pending_disk_unloaded_min_tick: None,
            pending_disk_unloaded_max_tick: None,
            last_unloaded_save_tick: i64::MIN,
            disk_world_gen: 0,
            disk_index_rev: 0,
            disk_segments: Vec::new(),
            spilled_seg_ids: HashSet::new(),
        }
    }
}

impl ServerScrubJournal {
    fn sync_disk_segs_if_changed(&mut self) {
        if !scrub_disk_is_open() {
            self.disk_world_gen = 0;
            self.disk_index_rev = 0;
            self.disk_segments.clear();
            return;
        }
        let wg = SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire);
        let rev = SCRUB_DISK_INDEX_REV.load(Ordering::Acquire);
        if self.disk_world_gen == wg && self.disk_index_rev == rev {
            return;
        }
        let (g, max_id, segs) = scrub_disk_list_server_segs();
        if g == 0 {
            self.disk_world_gen = 0;
            self.disk_index_rev = 0;
            self.disk_segments.clear();
            return;
        }
        let gen_changed = self.disk_world_gen != g;
        if self.next_seg_id <= max_id {
            self.next_seg_id = max_id.saturating_add(1);
        }
        self.disk_segments = segs;
        self.disk_world_gen = g;
        self.disk_index_rev = rev;
        if gen_changed {
            if !self.disk_segments.is_empty() && scrub_disk_has_server_unloaded() {
                self.pending_disk_unloaded = true;
                self.pending_disk_unloaded_min_tick =
                    self.disk_segments.first().map(|s| s.min_tick);
                self.pending_disk_unloaded_max_tick =
                    self.disk_segments.last().map(|s| s.max_tick);
            } else {
                self.pending_disk_unloaded = false;
                self.pending_disk_unloaded_min_tick = None;
                self.pending_disk_unloaded_max_tick = None;
            }
            if let Some(last_disk) = self.disk_segments.last()
                && self.last_recorded_tick.is_none_or(|t| t < last_disk.max_tick)
            {
                self.last_recorded_tick = Some(last_disk.max_tick);
                self.force_new_keyframe_segment = true;
            }
        }
    }

    fn spill_segment_to_disk(&mut self, game: &Game<'_>, seg_idx: usize, force_overwrite: bool) {
        if !scrub_disk_is_open() {
            return;
        }
        let Some(seg) = self.segments.get(seg_idx) else {
            return;
        };
        if !force_overwrite && self.spilled_seg_ids.contains(&seg.seg_id) {
            return;
        }
        let base_chunks = if seg.sealed_world_deltas.is_some() && !seg.is_keyframe {
            Some(reconstruct_chunks_before_seg(&self.segments, seg_idx))
        } else {
            None
        };
        let seg = &self.segments[seg_idx];
        let seed = if seg.sealed_mob_patches.is_none() {
            Some(&self.seal_known_mobs)
        } else {
            None
        };
        if let Some(sid) =
            scrub_disk_spill_server_segment(game, seg, seed, base_chunks.as_ref())
        {
            self.spilled_seg_ids.insert(sid);
        }
    }
    fn update_rrtl_stats_and_spill(&mut self) {
        let keep_lz4_count = 4usize;
        let sealed_indices: Vec<usize> = self
            .segments
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.sealed_mob_patches.is_some().then_some(i))
            .collect();
        if sealed_indices.len() > keep_lz4_count {
            let compact_end = sealed_indices.len() - keep_lz4_count;
            for &idx in &sealed_indices[..compact_end] {
                if let Some(blob) = self.segments[idx].sealed_mob_patches.as_mut() {
                    rrtl_compact_blob_to_zlib_in_ram(blob);
                }
            }
        }
        let mut ram = 0usize;
        let mut disk = 0usize;
        let mut raw = 0usize;
        let mut sealed = 0usize;
        for seg in &self.segments {
            if let Some(blob) = &seg.sealed_mob_patches {
                sealed += 1;
                ram += blob.ram_bytes();
                disk += blob.disk_bytes();
                raw += blob.raw_bytes();
            }
            if let Some(blob) = &seg.sealed_full_mobs {
                ram += blob.ram_bytes();
                disk += blob.disk_bytes();
                raw += blob.raw_bytes();
            }
            if let Some(blob) = &seg.sealed_world_deltas {
                ram += blob.ram_bytes();
                disk += blob.disk_bytes();
                raw += blob.raw_bytes();
            }
            if let Some(handle) = &seg.sealed_header {
                ram += handle.ram_bytes();
                raw += handle.raw_bytes();
            }
        }
        if scrub_disk_is_open() && ram > MAX_RRTL_SERVER_RAM_BYTES {
            let keep_hot = self.segments.len().saturating_sub(HOT_MOB_SEGMENTS + 2);
            for i in 0..keep_hot {
                if ram <= MAX_RRTL_SERVER_RAM_BYTES {
                    break;
                }
                let seg = &mut self.segments[i];
                if let Some(blob) = seg.sealed_mob_patches.as_mut() {
                    let before_ram = blob.ram_bytes();
                    if before_ram > 0
                        && rrtl_spill_server_blob(
                            seg.seg_id,
                            seg.branch_id,
                            seg.parent_seg_id,
                            seg.start_tick,
                            seg.end_tick,
                            blob,
                        )
                    {
                        ram = ram.saturating_sub(before_ram);
                        disk += blob.disk_bytes();
                    }
                }
            }
        }
        rrtl_update_server_stats(ram, disk, raw, sealed);
        let mem_line = compute_server_journal_mem_summary(&self.segments, &self.unloaded);
        set_server_journal_mem_summary(mem_line);
    }

    pub fn record_tick_inner(&mut self, game: &Game<'_>) {
        let t_start = std::time::Instant::now();
        self.sync_disk_segs_if_changed();
        let now = game.world.game_time;
        if self.last_recorded_tick == Some(now) {
            return;
        }
        rrtl_configure_world(&game.world_root, game.level.seed);
        if let Some(last) = self.last_recorded_tick
            && now < last
        {
            self.truncate_after_inner(now - 1);
        }

        let _m_tick_start = record_mem_server_tick_start(now);

        let t0 = std::time::Instant::now();
        let m_unl_0 = StatmMem::current();
        self.unloaded.observe_game(game, now);
        let m_unl_1 = StatmMem::current();
        let t_unloaded = t0.elapsed();
        let unl_baselines = self.unloaded.baselines.len();
        let unl_history = self
            .unloaded
            .history
            .values()
            .map(|v| v.len())
            .sum::<usize>();
        record_mem_unloaded(now, m_unl_0, m_unl_1, unl_baselines, unl_history);

        let max_limit = scrub_max_history_ticks().min(self.max_ticks);
        let effective_seg_ticks = (max_limit / 2).clamp(100, SERVER_SEGMENT_TICKS);
        let kf_stride_cap = if scrub_disk_is_open() {
            HEADER_KEYFRAME_STRIDE
        } else {
            HEADER_KEYFRAME_STRIDE_RAM
        };
        let effective_kf_stride = if scrub_disk_should_force_keyframe_per_seg()
            || max_limit <= 800
        {
            1
        } else {
            (max_limit / effective_seg_ticks)
                .max(1)
                .min(kf_stride_cap)
        };
        let start_new_segment = self.force_new_keyframe_segment
            || self
                .segments
                .back()
                .is_none_or(|seg| seg.ticks.len() >= effective_seg_ticks);
        let is_keyframe_seg = start_new_segment
            && (self.force_new_keyframe_segment
                || self.segments.is_empty()
                || self.segs_since_keyframe >= effective_kf_stride);
        if start_new_segment {
            self.force_new_keyframe_segment = false;
        }

        let any_menu_open = game.container.is_some()
            || game
                .lan
                .as_ref()
                .is_some_and(|h| h.hub.guests.iter().any(|g| g.menu.is_some()));

        let t_globals_start = std::time::Instant::now();
        let m_glob_0 = StatmMem::current();
        let (guests_cow, online) = cow_capture_guests(
            game,
            &mut self.cow_prev.guests,
            &mut self.cow_prev.guests_slice,
            false,
        );
        let (anchor_set, policy) = with_state(|st| {
            let anchors: HashSet<u128> =
                resolve_anchors(&st.anchor, &online, now, None).into_iter().collect();
            (anchors, st.scrub_policy)
        });

        let anchor_ids = if let Some(p) = &self.cow_prev.anchor_ids
            && **p == anchor_set
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(anchor_set);
            self.cow_prev.anchor_ids = Some(Arc::clone(&arc));
            arc
        };

        let rules = if let Some(p) = &self.cow_prev.rules
            && **p == game.ui.rules
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.ui.rules.clone());
            self.cow_prev.rules = Some(Arc::clone(&arc));
            arc
        };

        let gb_tag = game.border.pack();
        let border = if self.cow_prev.border_tag.as_ref() == Some(&gb_tag)
            && let Some(p) = &self.cow_prev.border
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.border.clone());
            self.cow_prev.border_tag = Some(gb_tag);
            self.cow_prev.border = Some(Arc::clone(&arc));
            arc
        };

        let bb_tag = game.bosses.bars.pack();
        let bossbars = if let Some(p) = &self.cow_prev.bossbars
            && **p == bb_tag
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(bb_tag);
            self.cow_prev.bossbars = Some(Arc::clone(&arc));
            arc
        };

        let f_tag = Some(game.fight.rreturn_pack());
        let fight_tag = if let Some(p) = &self.cow_prev.fight_tag
            && **p == f_tag
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(f_tag);
            self.cow_prev.fight_tag = Some(Arc::clone(&arc));
            arc
        };

        if !self.cow_prev.trader_disk_loaded {
            self.cow_prev.trader_disk_loaded = true;
            let disk_tag = read_dat(&trader_dat_path(&game.world_root));
            self.cow_prev.trader_tag = Some(Arc::new(disk_tag));
        }
        let trader_tag = if let Some(live_tag) = game.creatures.trader.to_save() {
            let live_opt = Some(live_tag);
            if let Some(p) = &self.cow_prev.trader_tag
                && **p == live_opt
            {
                Arc::clone(p)
            } else {
                let arc = Arc::new(live_opt);
                self.cow_prev.trader_tag = Some(Arc::clone(&arc));
                arc
            }
        } else if let Some(p) = &self.cow_prev.trader_tag {
            Arc::clone(p)
        } else {
            let arc = Arc::new(None);
            self.cow_prev.trader_tag = Some(Arc::clone(&arc));
            arc
        };

        let sb_tag = game.score.board.pack();
        let scoreboard = if self.cow_prev.scoreboard_tag.as_ref() == Some(&sb_tag)
            && let Some(p) = &self.cow_prev.scoreboard
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.score.board.clone());
            self.cow_prev.scoreboard_tag = Some(sb_tag);
            self.cow_prev.scoreboard = Some(Arc::clone(&arc));
            arc
        };

        let rs_tag = game.rand_sequences.to_nbt();
        let rand_sequences = if self.cow_prev.rand_seq_tag.as_ref() == Some(&rs_tag)
            && let Some(p) = &self.cow_prev.rand_sequences
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.rand_sequences.clone());
            self.cow_prev.rand_seq_tag = Some(rs_tag);
            self.cow_prev.rand_sequences = Some(Arc::clone(&arc));
            arc
        };

        let command_storage = if let Some(p) = &self.cow_prev.command_storage
            && **p == game.score.storage
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.score.storage.clone());
            self.cow_prev.command_storage = Some(Arc::clone(&arc));
            arc
        };

        let sw_map = snapshot_stopwatches_elapsed(&game.score.stopwatches);
        let stopwatches_elapsed = if let Some(p) = &self.cow_prev.stopwatches_elapsed
            && **p == sw_map
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(sw_map);
            self.cow_prev.stopwatches_elapsed = Some(Arc::clone(&arc));
            arc
        };

        let player_extra = if let Some(p) = &self.cow_prev.player_extra
            && **p == game.level.player_extra
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.level.player_extra.clone());
            self.cow_prev.player_extra = Some(Arc::clone(&arc));
            arc
        };

        let shoulder_time = if let Some(p) = &self.cow_prev.shoulder_time
            && **p == game.creatures.shoulder_time
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.creatures.shoulder_time.clone());
            self.cow_prev.shoulder_time = Some(Arc::clone(&arc));
            arc
        };

        let gw_cd = game.end.rreturn_gateway_cooldowns();
        let end_gateway_cooldowns = if let Some(p) = &self.cow_prev.end_gateway_cooldowns
            && **p == gw_cd
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(gw_cd);
            self.cow_prev.end_gateway_cooldowns = Some(Arc::clone(&arc));
            arc
        };

        let player_beds = if let Some(p) = &self.cow_prev.player_beds
            && **p == game.player_beds
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.player_beds.clone());
            self.cow_prev.player_beds = Some(Arc::clone(&arc));
            arc
        };

        let lead_killers = if let Some(p) = &self.cow_prev.lead_killers
            && **p == game.lead_killers
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.lead_killers.clone());
            self.cow_prev.lead_killers = Some(Arc::clone(&arc));
            arc
        };

        let cmd_post_effects = if let Some(p) = &self.cow_prev.cmd_post_effects
            && **p == game.cmds.post_effects
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.cmds.post_effects.clone());
            self.cow_prev.cmd_post_effects = Some(Arc::clone(&arc));
            arc
        };

        let mp_map = game
            .lan
            .as_ref()
            .map(|h| h.mob_players.clone())
            .unwrap_or_default();
        let mob_players = if let Some(p) = &self.cow_prev.mob_players
            && **p == mp_map
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(mp_map);
            self.cow_prev.mob_players = Some(Arc::clone(&arc));
            arc
        };

        let player_attachments = if let Some(p) = &self.cow_prev.player_attachments {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.player_state.attachments.clone());
            self.cow_prev.player_attachments = Some(Arc::clone(&arc));
            arc
        };

        let cur_ordered = game.rreturn_capture_ordered_state();
        let ordered_state = if let Some(p) = &self.cow_prev.ordered_state
            && p.eq_snapshot(&cur_ordered)
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(cur_ordered);
            self.cow_prev.ordered_state = Some(Arc::clone(&arc));
            arc
        };

        let t_globals = t_globals_start.elapsed();
        let m_glob_1 = StatmMem::current();
        record_mem_globals(
            now,
            m_glob_0,
            m_glob_1,
            guests_cow.len(),
            game.persist.raw.len(),
        );

        let mut header_chunks = HashMap::new();
        let mut header_chunk_ticks = HashMap::new();
        let mut header_block_entities = HashMap::new();
        let mut header_mobs = HashMap::new();
        let mut header_persist_raw = HashMap::new();
        let mut header_persist_uuids = HashMap::new();
        let mut header_inhabited = HashMap::new();
        let mut cow_levels = Vec::with_capacity(1 + game.levels.parked.len());

        let t_cow_0 = std::time::Instant::now();
        {
            let active_prev = self.cow_prev.levels.entry(game.dim).or_default();
            let active_cow = capture_cow_level_direct(
                game,
                game.dim,
                &game.world,
                active_prev,
                any_menu_open,
                is_keyframe_seg,
                start_new_segment,
            );
            if is_keyframe_seg {
                let (hc, ht, hbe, hm, hraw, hu, hinh) = snapshot_level_headers(active_prev);
                header_chunks.insert(game.dim, hc);
                header_chunk_ticks.insert(game.dim, ht);
                header_block_entities.insert(game.dim, hbe);
                header_mobs.insert(game.dim, hm);
                header_persist_raw.insert(game.dim, hraw);
                header_persist_uuids.insert(game.dim, hu);
                header_inhabited.insert(game.dim, hinh);
            }
            cow_levels.push((game.dim, active_cow));
        }

        for (&dim, parked) in &game.levels.parked {
            let p_prev = self.cow_prev.levels.entry(dim).or_default();
            let p_cow = capture_cow_parked_direct(
                game,
                dim,
                parked,
                p_prev,
                is_keyframe_seg,
                start_new_segment,
            );
            if is_keyframe_seg {
                let (hc, ht, hbe, hm, hraw, hu, hinh) = snapshot_level_headers(p_prev);
                header_chunks.insert(dim, hc);
                header_chunk_ticks.insert(dim, ht);
                header_block_entities.insert(dim, hbe);
                header_mobs.insert(dim, hm);
                header_persist_raw.insert(dim, hraw);
                header_persist_uuids.insert(dim, hu);
                header_inhabited.insert(dim, hinh);
            }
            cow_levels.push((dim, p_cow));
        }
        let t_cow = t_cow_0.elapsed();

        let fangs = if game.fangs.list.is_empty() {
            empty_fangs()
        } else {
            Arc::new(game.fangs.list.clone())
        };
        let ominous_spawners = if game.ominous_spawners.is_empty() {
            empty_ominous()
        } else {
            Arc::new(
                game.ominous_spawners
                    .iter()
                    .map(|s| {
                        (
                            s.id,
                            horizon_client::entity_nbt::ominous_item_spawner_to_nbt(
                                &s.item,
                                Vec3::new(s.position[0], s.position[1], s.position[2]),
                                s.spawn_item_after,
                                s.uuid,
                                s.raw.as_deref(),
                            ),
                        )
                    })
                    .collect(),
            )
        };
        let (command_clocks, command_clocks_ticking, command_clocks_delta) =
            cow_capture_command_clocks(&game.ui.command_clocks, &mut self.cow_prev);
        let portals_entities = if game.portals.entities.is_empty() {
            self.cow_prev.portals_entities = None;
            empty_portals_entities()
        } else if let Some(p) = &self.cow_prev.portals_entities
            && p.len() == game.portals.entities.len()
            && p.iter().all(|(k, v)| game.portals.entities.get(k).is_some_and(|lv| portal_to_disk(*v) == portal_to_disk(*lv)))
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.portals.entities.clone());
            self.cow_prev.portals_entities = Some(Arc::clone(&arc));
            arc
        };
        let lectern_pulses = if game.lectern_pulses.is_empty() {
            self.cow_prev.lectern_pulses = None;
            empty_lectern_pulses()
        } else if let Some(p) = &self.cow_prev.lectern_pulses && **p == game.lectern_pulses {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.lectern_pulses.clone());
            self.cow_prev.lectern_pulses = Some(Arc::clone(&arc));
            arc
        };
        let lid_openers = if game.lid_openers.is_empty() {
            self.cow_prev.lid_openers = None;
            empty_lid_openers()
        } else if let Some(p) = &self.cow_prev.lid_openers && **p == game.lid_openers {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.lid_openers.clone());
            self.cow_prev.lid_openers = Some(Arc::clone(&arc));
            arc
        };
        let entity_attachments = if game.entity_attachments.is_empty() {
            self.cow_prev.entity_attachments = None;
            empty_entity_attachments()
        } else if let Some(p) = &self.cow_prev.entity_attachments
            && p.len() == game.entity_attachments.len()
            && p.iter().all(|(k, v)| game.entity_attachments.get(k).is_some_and(|lv| v.to_nbt() == lv.to_nbt()))
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(game.entity_attachments.clone());
            self.cow_prev.entity_attachments = Some(Arc::clone(&arc));
            arc
        };
        let guest_attachments = match &game.lan {
            Some(host) if host.hub.guests.iter().any(|g| !g.attachments.to_nbt().is_empty()) => {
                let cur: HashMap<u128, Attachments> = host.hub.guests.iter().map(|g| (g.uuid, (*g.attachments).clone())).collect();
                if let Some(p) = &self.cow_prev.guest_attachments
                    && p.len() == cur.len()
                    && p.iter().all(|(k, v)| cur.get(k).is_some_and(|lv| v.to_nbt() == lv.to_nbt()))
                {
                    Arc::clone(p)
                } else {
                    let arc = Arc::new(cur);
                    self.cow_prev.guest_attachments = Some(Arc::clone(&arc));
                    arc
                }
            }
            _ => {
                self.cow_prev.guest_attachments = None;
                empty_guest_attachments()
            }
        };
        let scheduled_events = if game.fns.schedule.is_empty() {
            self.cow_prev.scheduled_events = None;
            empty_scheduled()
        } else {
            let cur = capture_timer_queue(&game.fns.schedule);
            if let Some(p) = &self.cow_prev.scheduled_events
                && p.len() == cur.len()
                && p.iter().zip(cur.iter()).all(|(a, b)| a.id == b.id && a.time == b.time && a.seq == b.seq)
            {
                Arc::clone(p)
            } else {
                let arc = Arc::new(cur);
                self.cow_prev.scheduled_events = Some(Arc::clone(&arc));
                arc
            }
        };

        let globals_cand = ServerTickGlobals {
            anchor_ids,
            policy,
            health_rules: game.world.health_rules,
            rules,
            border,
            bossbars,
            sculk_darkness: game.sculk.darkness,
            fight_tag,
            trader_tag,
            rand_sequences,
            difficulty: game.ui.difficulty,
            difficulty_locked: game.level.difficulty_locked,
            clock_rate: game.clock.rate(),
            clock_frozen: game.clock.frozen(),
            time_rate: game.ui.clock.rate,
            time_partial: game.ui.clock.partial,
            time_paused: game.ui.clock.paused,
            command_clocks,
            command_clocks_ticking,
            world_spawn: game.level.world_spawn,
            world_spawn_angle: game.level.world_spawn_angle,
            tnt_seq: capture_tnt_seq_snapshot(),
            village_siege: current_village_siege(),
            player_extra,
            shoulder_time,
            fangs,
            ominous_spawners,
            portals_entities,
            end_gateway_cooldowns,
            lectern_pulses,
            player_beds,
            sleep_seen: game.sleep_seen,
            lead_killers,
            lid_openers,
            entity_attachments,
            player_attachments,
            guest_attachments,
            scheduled_events,
            scoreboard,
            command_storage,
            stopwatches_elapsed,
            cmd_post_effects,
            mob_players,
            client_using: game.using,
            client_use_duration: game.use_duration,
            client_crossbow_sounds: game.crossbow_sounds,
        };
        let globals = if let Some(prev_g) = &self.cow_prev.globals
            && server_tick_globals_eq(prev_g, &globals_cand)
        {
            Arc::clone(prev_g)
        } else {
            let arc = Arc::new(globals_cand);
            self.cow_prev.globals = Some(Arc::clone(&arc));
            arc
        };

        let record = ServerTickRecord {
            game_time: now,
            day_time: game.world.day_time,
            weather: game.world.weather,
            sculk_tracker: game.sculk.tracker,
            next_entity: game.next_entity,
            ticked_entities_through: game.ticked_entities_through,
            det_rng_uniquifier: current_det_rng_uniquifier(),
            ordered_state,
            cat_tick: game.creatures.cat.next_tick,
            phantom_tick: game.stats.rreturn_phantom_tick(),
            patrol_next_tick: game.rreturn_patrol_next_tick(),
            trader_tick_delay: current_trader_tick_delay(),
            trader_dirty: game.creatures.trader.to_save().is_some(),
            command_clocks_delta,
            globals,
            guests: guests_cow,
            levels: TickLevels::from_vec(cow_levels),
        };

        if start_new_segment {
            let seg_id = self.next_seg_id;
            self.next_seg_id += 1;
            let parent_seg_id = self.segments.back().map_or(0, |s| s.seg_id);
            let branch_id = rrtl_active_branch();
            if is_keyframe_seg {
                self.segs_since_keyframe = 1;
            } else {
                self.segs_since_keyframe += 1;
            }
            let mut ticks = Vec::with_capacity(effective_seg_ticks);
            ticks.push(record);
            self.segments.push_back(ServerSegment {
                seg_id,
                branch_id,
                parent_seg_id,
                is_keyframe: is_keyframe_seg,
                start_tick: now,
                end_tick: now,
                sealed_mob_patches: None,
                sealed_full_mobs: None,
                sealed_world_deltas: None,
                sealed_header: None,
                sealed_world_counts: [0; 5],
                dim_table: Vec::new(),
                header_chunks,
                header_chunk_meta: HashMap::new(),
                header_chunk_ticks,
                header_block_entities,
                header_mobs,
                header_persist_raw,
                header_persist_uuids,
                header_inhabited,
                ticks,
            });
            if self.segments.len() > HOT_MOB_SEGMENTS {
                let idx = self.segments.len() - HOT_MOB_SEGMENTS - 1;
                let mut known = std::mem::take(&mut self.seal_known_mobs);
                self.segments[idx].seal_mobs_to_rrtl(&mut known);
                self.seal_known_mobs = known;
                if self.segments.len() > HOT_FULL_MOB_SEGMENTS {
                    let fidx = self.segments.len() - HOT_FULL_MOB_SEGMENTS - 1;
                    if scrub_disk_is_open() && !self.spilled_seg_ids.contains(&self.segments[fidx].seg_id) {
                        self.spill_segment_to_disk(game, fidx, false);
                    }
                    seal_segment_full_mobs(&mut self.segments[fidx], game);
                    let mut known_chunks = std::mem::take(&mut self.seal_world_chunks);
                    seal_segment_world_deltas(&mut self.segments[fidx], game, &mut known_chunks);
                    self.seal_world_chunks = known_chunks;
                    seal_segment_header(&mut self.segments[fidx], game);
                }
                seal_unloaded_baselines_batch(&mut self.unloaded, game, 64);
                self.update_rrtl_stats_and_spill();
                horizon_threads::release_free_memory();
            }
        } else if let Some(seg) = self.segments.back_mut() {
            seg.end_tick = now;
            seg.ticks.push(record);
        }

        self.total_ticks += 1;
        if scrub_disk_is_open() {
            let sealed_limit = self.segments.len().saturating_sub(HOT_MOB_SEGMENTS);
            for idx in 0..sealed_limit {
                if let Some(seg) = self.segments.get(idx)
                    && seg.sealed_mob_patches.is_some()
                    && !self.spilled_seg_ids.contains(&seg.seg_id)
                {
                    self.spill_segment_to_disk(game, idx, false);
                    break;
                }
            }
            if self.unloaded.dirty_rev != self.unloaded_saved_rev
                && !self.spilled_seg_ids.is_empty()
                && now.saturating_sub(self.last_unloaded_save_tick) >= 1200
            {
                self.ensure_disk_unloaded_loaded(game);
                scrub_disk_save_server_unloaded(game, &self.unloaded);
                self.unloaded_saved_rev = self.unloaded.dirty_rev;
                self.last_unloaded_save_tick = now;
            }
        }
        let mut spilled_on_evict = false;
        while self.total_ticks > max_limit {
            let next_kf = (1..self.segments.len()).find(|&i| self.segments[i].is_keyframe);
            let Some(drop_count) = next_kf else {
                break;
            };
            let drop_ticks: usize = self
                .segments
                .iter()
                .take(drop_count)
                .map(|s| s.ticks.len())
                .sum();
            if self.total_ticks.saturating_sub(drop_ticks) < max_limit {
                break;
            }
            if scrub_disk_is_open() {
                for idx in 0..drop_count {
                    self.spill_segment_to_disk(game, idx, false);
                }
                spilled_on_evict = true;
            }
            for _ in 0..drop_count {
                if let Some(evicted) = self.segments.pop_front() {
                    self.total_ticks = self.total_ticks.saturating_sub(evicted.ticks.len());
                }
            }
            self.sync_disk_segs_if_changed();
            if let Some(oldest) = self.segments.front() {
                let keep_after = self.time_range().map(|(m, _)| m).unwrap_or(oldest.start_tick);
                self.unloaded.evict_before(keep_after);
                if self.pending_disk_unloaded {
                    self.pending_disk_unloaded_min_tick = Some(
                        self.pending_disk_unloaded_min_tick
                            .map_or(keep_after, |m| m.max(keep_after)),
                    );
                }
            }
        }
        if spilled_on_evict && self.unloaded.dirty_rev != self.unloaded_saved_rev {
            self.ensure_disk_unloaded_loaded(game);
            scrub_disk_save_server_unloaded(game, &self.unloaded);
            self.unloaded_saved_rev = self.unloaded.dirty_rev;
            self.last_unloaded_save_tick = now;
        }
        self.last_recorded_tick = Some(now);
        let total_elapsed = t_start.elapsed();
        record_server_tick_perf(
            total_elapsed.as_micros() as u64,
            t_unloaded.as_micros() as u64,
            0,
            t_globals.as_micros() as u64,
            t_cow.as_micros() as u64,
        );
        let m_end = StatmMem::current();
        record_mem_server_tick_end(now, m_end);
    }

}
