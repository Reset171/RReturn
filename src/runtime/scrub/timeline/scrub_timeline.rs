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
use super::scrub_disk_codec::disk_to_pooled_chunk_lazy;
use super::scrub_disk_pools_codec::{
    apply_disk_pools_to_ring, client_pools_to_disk, hydrate_pending_particle_templates,
};
use super::scrub_disk_store::{
    SCRUB_DISK_CLIENT_MIN_TICK, SCRUB_DISK_INDEX_REV, SCRUB_DISK_WORLD_GEN,
    scrub_disk_get_client_blocks, scrub_disk_get_client_decoded, scrub_disk_has_client_pools,
    scrub_disk_is_open, scrub_disk_list_client_segs, scrub_disk_prefetch_client,
    scrub_disk_save_client_pools, scrub_disk_spill_client_segment,
    scrub_disk_take_or_load_client_pools, scrub_disk_truncate_after,
    scrub_disk_try_take_client_pools, scrub_disk_warm_client_blocks,
};
use super::scrub_disk_types::{
    DiskClientContinuityTick, DiskClientFrame, DiskClientPools, DiskClientSegBlocks,
    DiskClientSegFull, DiskClientSegMeta, DiskClientTickBlocks, DiskParticleTemplate,
    DiskPooledChunk, DiskSectionData,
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
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::Ordering,
    },
};


use super::scrub_timeline_types::*;

pub struct ScrubHistoryRing {
    pub frames: VecDeque<TickHistoryFrame>,
    pub last_world_revision: u64,
    pub last_chunks_membership_rev: u64,
    pub last_chunks_touch_cursor: (u64, u64),
    pub last_rollback_epoch: u64,
    pub last_dim: Option<Dim>,
    pub reference_chunks: FxHashMap<(i32, i32), Arc<Chunk>>,
    pub unloaded_chunks: HashMap<(Dim, i32, i32), (i64, Arc<Chunk>)>,
    pub dim_snapshots: HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>>,
    pub dim_visuals: HashMap<Dim, ClientDimVisualState>,
    pub dim_snapshot_ticks: HashMap<Dim, i64>,
    pub carried_sounds: Vec<SoundRecord>,
    pub sound_rng_seq: u64,
    pub max_sound_lookback_ticks: i64,
    pub entity_pool: PreviewEntityPool,
    pub evictions_since_gc: usize,
    pub particle_templates: Vec<Particle>,
    pub prev_particle_positions:
        Vec<(u32, u32, horizon_client::particles::ParticleType, i32, [u64; 3])>,
    pub next_particle_id: u32,
    pub next_client_seg_id: u64,
    pub unsealed_inline_frames: usize,
    pub sealed_world_deltas: HashMap<u64, SealedClientWdSeg>,
    pub sealed_wd_lru: RefCell<VecDeque<(u64, Arc<HashMap<usize, TickWorldDeltas>>)>>,
    pub checkpoint_markers: Vec<i64>,
    pub dim_markers: Vec<(i64, Dim)>,
    pub damage_markers: Vec<i64>,
    pub disk_world_gen: u64,
    pub disk_index_rev: u64,
    pub disk_client_segs: Vec<DiskClientSegMeta>,
    pub pending_disk_particles: Vec<Option<DiskParticleTemplate>>,
    pub pending_disk_section_data: Vec<DiskSectionData>,
    pub pending_disk_sections_decoded: Vec<Option<Arc<Section>>>,
    pub pending_disk_unloaded_chunks: Vec<(Dim, i32, i32, i64, DiskPooledChunk)>,
    pub superseded_disk_unloaded: HashSet<(Dim, i32, i32)>,
    pub pending_disk_dim_snapshots: HashMap<Dim, (i64, Vec<DiskPooledChunk>)>,
    pub deferred_live_particles: Vec<Particle>,
    pub startup_pools_resolved: bool,
    pub pools_dirty: bool,
    pub last_pools_save_tick: i64,
    pub spilled_until_tick: i64,
    last_border_tag: Option<Tag>,
    last_border: Option<Arc<WorldBorder>>,
    last_boss_overlay: Option<Arc<BossOverlay>>,
    last_be_anims: Option<Arc<BlockEntityAnims>>,
    last_rare: Option<Arc<TickFrameRare>>,
    last_items: Arc<[EntityPoseRecord]>,
    last_boats: Arc<[EntityPoseRecord]>,
    last_carts: Arc<[EntityPoseRecord]>,
    last_dyn_entities: Option<Arc<TickDynEntities>>,
    last_inventory: Option<Arc<Vec<Option<ItemStack>>>>,
    last_armor: Option<Arc<[Option<ItemStack>; 4]>>,
    last_offhand: Option<Arc<Option<ItemStack>>>,
    last_paintings_stamp: Option<horizon_client::join_seq::ListStamp>,
    last_paintings: Arc<Vec<Painting>>,
    last_frames_stamp: Option<horizon_client::join_seq::ListStamp>,
    last_item_frames: Arc<Vec<ItemFrame>>,
    last_stands_stamp: Option<horizon_client::join_seq::ListStamp>,
    last_armor_stands: Arc<Vec<ArmorStand>>,
    last_cushions_stamp: Option<horizon_client::join_seq::ListStamp>,
    last_cushions: Arc<Vec<Cushion>>,
    last_others: Arc<Vec<OtherEntity>>,
    last_breath: Arc<Vec<BreathSnapshot>>,
    last_fangs: Arc<Vec<super::super::fangs::Fangs>>,
    last_carried: Option<Arc<Option<ItemStack>>>,
    last_craft_grid: Option<Arc<Vec<Option<ItemStack>>>>,
    last_ender_items: Option<Arc<Vec<Option<ItemStack>>>>,
    last_visible_hands: Option<Arc<[(usize, Option<ItemStack>); 2]>>,
    last_ui: Option<Arc<ClientUiSnapshot>>,
    last_open_bes: Option<Arc<Vec<((i32, i32, i32), BlockEntity)>>>,
    last_visual_fx: Option<Arc<ClientVisualFxSnapshot>>,
}

pub fn extract_chunk_deltas(
    old_chunks: &FxHashMap<(i32, i32), Arc<Chunk>>,
    new_chunks: &FxHashMap<(i32, i32), Arc<Chunk>>,
) -> (
    Vec<BlockDeltaRecord>,
    Vec<SectionSwapDelta>,
    Vec<BiomeDeltaRecord>,
    Vec<LightDeltaRecord>,
) {
    let mut deltas = Vec::new();
    let mut swaps = Vec::new();
    let mut biome_deltas = Vec::new();
    let mut light_deltas = Vec::new();
    for (&(cx, cz), live_chunk) in new_chunks.iter() {
        let Some(old_chunk) = old_chunks.get(&(cx, cz)) else {
            continue;
        };
        if Arc::ptr_eq(live_chunk, old_chunk) {
            continue;
        }
        let min_y = live_chunk.min_y();
        for (s_idx, live_sec) in live_chunk.sections.iter().enumerate() {
            let Some(old_sec) = old_chunk.sections.get(s_idx) else {
                continue;
            };
            if Arc::ptr_eq(live_sec, old_sec) {
                continue;
            }
            if old_sec.biomes != live_sec.biomes {
                biome_deltas.push(BiomeDeltaRecord {
                    cx,
                    cz,
                    s_idx,
                    old_biomes: old_sec.biomes.clone(),
                    new_biomes: live_sec.biomes.clone(),
                });
            }
            if !old_sec.light.same_as(&live_sec.light) {
                light_deltas.push(LightDeltaRecord {
                    cx,
                    cz,
                    s_idx,
                    old_light: old_sec.light.clone(),
                    new_light: live_sec.light.clone(),
                });
            }
            if let (Some(u1), Some(u2)) = (old_sec.blocks.uniform(), live_sec.blocks.uniform()) {
                if u1 == u2 {
                    continue;
                }
            }
            if old_sec.blocks == live_sec.blocks {
                continue;
            }
            let y_base = min_y + (s_idx as i32) * 16;
            let x_base = cx * 16;
            let z_base = cz * 16;
            let mut sec_changes = Vec::new();
            let mut overflow = false;
            'scan: for sy in 0..16 {
                for sz in 0..16 {
                    for sx in 0..16 {
                        let idx = ((sy << 8) | (sz << 4) | sx) as usize;
                        let want = live_sec.get(idx);
                        let prev = old_sec.get(idx);
                        if prev != want {
                            if sec_changes.len() >= SECTION_SWAP_THRESHOLD {
                                overflow = true;
                                break 'scan;
                            }
                            sec_changes.push(BlockDeltaRecord {
                                x: x_base + sx,
                                y: y_base + sy,
                                z: z_base + sz,
                                old_state: prev,
                                new_state: want,
                            });
                        }
                    }
                }
            }
            if overflow {
                swaps.push(SectionSwapDelta {
                    cx,
                    cz,
                    s_idx,
                    old_section: Arc::clone(old_sec),
                    new_section: Arc::clone(live_sec),
                });
            } else {
                deltas.extend(sec_changes);
            }
        }
    }
    (deltas, swaps, biome_deltas, light_deltas)
}

fn open_container_be_equal(a: &BlockEntity, b: &BlockEntity) -> bool {
    match (a, b) {
        (BlockEntity::Chest(x), BlockEntity::Chest(y)) => x == y,
        (BlockEntity::Furnace(x), BlockEntity::Furnace(y)) => {
            x.kind == y.kind
                && x.lit_remaining == y.lit_remaining
                && x.lit_total == y.lit_total
                && x.cooking_timer == y.cooking_timer
                && x.cooking_total == y.cooking_total
                && x.speed == y.speed
                && x.items == y.items
        }
        (BlockEntity::Brewing(x), BlockEntity::Brewing(y)) => {
            x.brew_time == y.brew_time
                && x.total_brew_time == y.total_brew_time
                && x.fuel == y.fuel
                && x.total_fuel == y.total_fuel
                && x.speed == y.speed
                && x.ingredient == y.ingredient
                && x.last_bottles == y.last_bottles
                && x.items == y.items
        }
        (BlockEntity::Crafter(x), BlockEntity::Crafter(y)) => {
            x.items == y.items
                && x.disabled == y.disabled
                && x.triggered == y.triggered
                && x.crafting_ticks == y.crafting_ticks
                && x.state_triggered == y.state_triggered
        }
        _ => false,
    }
}

pub fn open_container_bes_equal(
    a: &[((i32, i32, i32), BlockEntity)],
    b: &[((i32, i32, i32), BlockEntity)],
) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|((pa, ba), (pb, bb))| pa == pb && open_container_be_equal(ba, bb))
}

impl ScrubHistoryRing {
    pub fn new() -> Self {
        Self {
            frames: VecDeque::with_capacity(1200),
            last_world_revision: 0,
            last_chunks_membership_rev: 0,
            last_chunks_touch_cursor: (0, 0),
            last_rollback_epoch: get_rollback_epoch(),
            last_dim: None,
            reference_chunks: FxHashMap::default(),
            unloaded_chunks: HashMap::new(),
            dim_snapshots: HashMap::new(),
            dim_visuals: HashMap::new(),
            dim_snapshot_ticks: HashMap::new(),
            carried_sounds: Vec::new(),
            sound_rng_seq: 1,
            max_sound_lookback_ticks: 300,
            entity_pool: PreviewEntityPool::default(),
            evictions_since_gc: 0,
            particle_templates: Vec::new(),
            prev_particle_positions: Vec::new(),
            next_particle_id: 1,
            next_client_seg_id: 1,
            unsealed_inline_frames: 0,
            sealed_world_deltas: HashMap::new(),
            sealed_wd_lru: RefCell::new(VecDeque::new()),
            checkpoint_markers: Vec::new(),
            dim_markers: Vec::new(),
            damage_markers: Vec::new(),
            disk_world_gen: 0,
            disk_index_rev: 0,
            disk_client_segs: Vec::new(),
            pending_disk_particles: Vec::new(),
            pending_disk_section_data: Vec::new(),
            pending_disk_sections_decoded: Vec::new(),
            pending_disk_unloaded_chunks: Vec::new(),
            superseded_disk_unloaded: HashSet::new(),
            pending_disk_dim_snapshots: HashMap::new(),
            deferred_live_particles: Vec::new(),
            startup_pools_resolved: true,
            pools_dirty: false,
            last_pools_save_tick: i64::MIN,
            spilled_until_tick: i64::MIN,
            last_border_tag: None,
            last_border: None,
            last_boss_overlay: None,
            last_be_anims: None,
            last_rare: None,
            last_items: empty_entity_poses(),
            last_boats: empty_entity_poses(),
            last_carts: empty_entity_poses(),
            last_dyn_entities: None,
            last_inventory: None,
            last_armor: None,
            last_offhand: None,
            last_paintings_stamp: None,
            last_paintings: Arc::new(Vec::new()),
            last_frames_stamp: None,
            last_item_frames: Arc::new(Vec::new()),
            last_stands_stamp: None,
            last_armor_stands: Arc::new(Vec::new()),
            last_cushions_stamp: None,
            last_cushions: Arc::new(Vec::new()),
            last_others: Arc::new(Vec::new()),
            last_breath: Arc::new(Vec::new()),
            last_fangs: Arc::new(Vec::new()),
            last_carried: None,
            last_craft_grid: None,
            last_ender_items: None,
            last_visible_hands: None,
            last_ui: None,
            last_open_bes: None,
            last_visual_fx: None,
        }
    }

    pub fn clear(&mut self) {
        self.frames.clear();
        clear_client_continuity();
        self.last_world_revision = 0;
        self.last_chunks_membership_rev = 0;
        self.last_chunks_touch_cursor = (0, 0);
        self.last_rollback_epoch = get_rollback_epoch();
        self.last_dim = None;
        self.reference_chunks.clear();
        self.unloaded_chunks.clear();
        self.dim_snapshots.clear();
        self.dim_visuals.clear();
        self.dim_snapshot_ticks.clear();
        self.carried_sounds.clear();
        self.sound_rng_seq = 1;
        self.max_sound_lookback_ticks = 300;
        self.entity_pool.clear();
        self.evictions_since_gc = 0;
        self.particle_templates.clear();
        self.prev_particle_positions.clear();
        self.next_particle_id = 1;
        self.next_client_seg_id = 1;
        self.unsealed_inline_frames = 0;
        self.sealed_world_deltas.clear();
        self.sealed_wd_lru.borrow_mut().clear();
        rrtl_clear_client();
        self.checkpoint_markers.clear();
        self.dim_markers.clear();
        self.damage_markers.clear();
        self.disk_world_gen = 0;
        self.disk_index_rev = 0;
        self.disk_client_segs.clear();
        self.pending_disk_particles.clear();
        self.pending_disk_section_data.clear();
        self.pending_disk_sections_decoded.clear();
        self.pending_disk_unloaded_chunks.clear();
        self.superseded_disk_unloaded.clear();
        self.pending_disk_dim_snapshots.clear();
        self.deferred_live_particles.clear();
        self.startup_pools_resolved = true;
        self.pools_dirty = false;
        self.last_pools_save_tick = i64::MIN;
        self.spilled_until_tick = i64::MIN;
        self.last_border_tag = None;
        self.last_border = None;
        self.last_boss_overlay = None;
        self.last_be_anims = None;
        self.last_rare = None;
        self.last_items = empty_entity_poses();
        self.last_boats = empty_entity_poses();
        self.last_carts = empty_entity_poses();
        self.last_dyn_entities = None;
        self.last_inventory = None;
        self.last_armor = None;
        self.last_offhand = None;
        self.last_paintings_stamp = None;
        self.last_paintings = Arc::new(Vec::new());
        self.last_frames_stamp = None;
        self.last_item_frames = Arc::new(Vec::new());
        self.last_stands_stamp = None;
        self.last_armor_stands = Arc::new(Vec::new());
        self.last_cushions_stamp = None;
        self.last_cushions = Arc::new(Vec::new());
        self.last_others = Arc::new(Vec::new());
        self.last_breath = Arc::new(Vec::new());
        self.last_fangs = Arc::new(Vec::new());
        self.last_carried = None;
        self.last_craft_grid = None;
        self.last_ender_items = None;
        self.last_visible_hands = None;
        self.last_ui = None;
        self.last_open_bes = None;
        self.last_visual_fx = None;
        set_client_ring_mem_summary(String::new());
    }

    pub fn ram_time_range(&self) -> Option<(i64, i64)> {
        let first = self.frames.front()?.game_time;
        let last = self.frames.back()?.game_time;
        Some((first, last))
    }

    pub fn disk_time_range(&self) -> Option<(i64, i64)> {
        let atomic_min = SCRUB_DISK_CLIENT_MIN_TICK.load(Ordering::Acquire);
        if atomic_min == i64::MAX || self.disk_client_segs.is_empty() {
            return None;
        }
        let first = self.disk_client_segs.first()?.min_tick.max(atomic_min);
        let last = self.disk_client_segs.last()?.max_tick;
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

    pub fn sync_disk_segs_if_changed(&mut self) {
        if !scrub_disk_is_open() {
            self.disk_world_gen = 0;
            self.disk_index_rev = 0;
            self.disk_client_segs.clear();
            return;
        }
        let wg = SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire);
        let rev = SCRUB_DISK_INDEX_REV.load(Ordering::Acquire);
        if self.disk_world_gen == wg && self.disk_index_rev == rev {
            return;
        }
        let (g, segs) = scrub_disk_list_client_segs();
        if g == 0 {
            self.disk_world_gen = 0;
            self.disk_index_rev = 0;
            self.disk_client_segs.clear();
            return;
        }
        self.disk_client_segs = segs;
        self.disk_world_gen = g;
        self.disk_index_rev = rev;
    }

    fn seed_entity_pool_last_tick_from_disk(&mut self, dmax: i64) {
        for &id in self.entity_pool.dropped.keys() {
            self.entity_pool.entity_last_tick.entry((0, id)).or_insert(dmax);
        }
        for &id in self.entity_pool.orbs.keys() {
            self.entity_pool.entity_last_tick.entry((1, id)).or_insert(dmax);
        }
        for &id in self.entity_pool.tnts.keys() {
            self.entity_pool.entity_last_tick.entry((2, id)).or_insert(dmax);
        }
        for &id in self.entity_pool.falling.keys() {
            self.entity_pool.entity_last_tick.entry((3, id)).or_insert(dmax);
        }
        for &id in self.entity_pool.boats.keys() {
            self.entity_pool.entity_last_tick.entry((4, id)).or_insert(dmax);
        }
        for &id in self.entity_pool.carts.keys() {
            self.entity_pool.entity_last_tick.entry((5, id)).or_insert(dmax);
        }
        for &id in self.entity_pool.projectiles.keys() {
            self.entity_pool.entity_last_tick.entry((6, id)).or_insert(dmax);
        }
        for &id in self.entity_pool.crystals.keys() {
            self.entity_pool.entity_last_tick.entry((7, id)).or_insert(dmax);
        }
        for &id in self.entity_pool.tridents.keys() {
            self.entity_pool.entity_last_tick.entry((8, id)).or_insert(dmax);
        }
        for &id in self.entity_pool.rockets.keys() {
            self.entity_pool.entity_last_tick.entry((9, id)).or_insert(dmax);
        }
    }

    pub fn sync_disk_client_world(&mut self, game: &Game<'_>) {
        if !scrub_disk_is_open() {
            self.disk_world_gen = 0;
            self.disk_index_rev = 0;
            self.disk_client_segs.clear();
            return;
        }
        let wg = SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire);
        let rev = SCRUB_DISK_INDEX_REV.load(Ordering::Acquire);
        if self.disk_world_gen != wg {
            let (g, segs) = scrub_disk_list_client_segs();
            if g == 0 {
                self.disk_world_gen = 0;
                self.disk_index_rev = 0;
                self.disk_client_segs.clear();
                return;
            }
            if self.disk_world_gen != 0 {
                self.clear();
            }
            self.disk_world_gen = g;
            self.disk_index_rev = rev;
            self.disk_client_segs = segs;
            self.spilled_until_tick = self
                .disk_client_segs
                .last()
                .map(|s| s.max_tick)
                .unwrap_or(i64::MIN);
            if self.spilled_until_tick > i64::MIN
                && self
                    .frames
                    .front()
                    .is_some_and(|f| f.game_time <= self.spilled_until_tick)
            {
                let cutoff = self.spilled_until_tick;
                self.frames.retain(|f| f.game_time > cutoff);
                self.prune_sealed_world_deltas();
                self.unsealed_inline_frames = self
                    .frames
                    .iter()
                    .filter(|f| matches!(f.particles, ParticleFrameRef::Inline(_)))
                    .count();
                self.reference_chunks.clear();
            }
            if !self.disk_client_segs.is_empty() || scrub_disk_has_client_pools() {
                self.startup_pools_resolved = false;
                self.poll_startup_disk_pools(game, false);
            } else {
                self.startup_pools_resolved = true;
            }
        } else {
            if self.disk_index_rev != rev {
                self.sync_disk_segs_if_changed();
            }
            if !self.startup_pools_resolved {
                self.poll_startup_disk_pools(game, false);
            }
        }
    }

    pub fn hydrate_disk_unloaded_chunks_if_needed(&mut self) {
        if self.pending_disk_unloaded_chunks.is_empty() {
            return;
        }
        let items = std::mem::take(&mut self.pending_disk_unloaded_chunks);
        for (dim, cx, cz, tick, cd) in items {
            let key = (dim, cx, cz);
            if self.superseded_disk_unloaded.contains(&key)
                || self.unloaded_chunks.contains_key(&key)
            {
                continue;
            }
            if let Some(chunk) = disk_to_pooled_chunk_lazy(
                &cd,
                &self.pending_disk_section_data,
                &mut self.pending_disk_sections_decoded,
            ) {
                self.unloaded_chunks.insert(key, (tick, Arc::new(chunk)));
            }
        }
        if self.pending_disk_dim_snapshots.is_empty() {
            self.pending_disk_section_data.clear();
            self.pending_disk_sections_decoded.clear();
        }
    }

    pub fn hydrate_disk_dim_snapshot(&mut self, dim: Dim) {
        let Some((tick, chunks)) = self.pending_disk_dim_snapshots.remove(&dim) else {
            return;
        };
        if !self.dim_snapshots.contains_key(&dim) {
            let mut map: FxHashMap<(i32, i32), Arc<Chunk>> = FxHashMap::default();
            map.reserve(chunks.len());
            for cd in chunks {
                if let Some(chunk) = disk_to_pooled_chunk_lazy(
                    &cd,
                    &self.pending_disk_section_data,
                    &mut self.pending_disk_sections_decoded,
                ) {
                    map.insert((chunk.x, chunk.z), Arc::new(chunk));
                }
            }
            self.dim_snapshots.insert(dim, map);
            self.dim_snapshot_ticks.entry(dim).or_insert(tick);
        }
        if self.pending_disk_dim_snapshots.is_empty()
            && self.pending_disk_unloaded_chunks.is_empty()
        {
            self.pending_disk_section_data.clear();
            self.pending_disk_sections_decoded.clear();
        }
    }

    fn apply_disk_pools_merged(&mut self, pools: DiskClientPools, world_seed: i64) {
        let live_mobs = std::mem::take(&mut self.entity_pool.mob_templates);
        let live_mob_ticks = std::mem::take(&mut self.entity_pool.mob_template_ticks);
        let live_mob_latest = std::mem::take(&mut self.entity_pool.mob_latest);
        let live_particles = std::mem::take(&mut self.particle_templates);
        let live_deferred = std::mem::take(&mut self.deferred_live_particles);
        let had_live_mobs = !live_mobs.is_empty();
        let had_live_particles = !live_particles.is_empty() || !live_deferred.is_empty();

        apply_disk_pools_to_ring(self, pools, world_seed);

        if had_live_mobs {
            let mob_offset = self.entity_pool.mob_templates.len() as u32;
            self.entity_pool.mob_templates.extend(live_mobs);
            self.entity_pool.mob_template_ticks.extend(live_mob_ticks);
            self.entity_pool.mob_templates_by_kind.clear();
            for (i, slot) in self.entity_pool.mob_templates.iter().enumerate() {
                if let Some(MobTemplateSlot::Live(m)) = slot {
                    self.entity_pool
                        .mob_templates_by_kind
                        .entry(m.kind.id.clone())
                        .or_default()
                        .push(i as u32);
                }
            }
            for (mob_id, idx) in live_mob_latest {
                self.entity_pool.mob_latest.insert(mob_id, idx + mob_offset);
            }
            if mob_offset > 0 {
                for frame in &mut self.frames {
                    if let MobPoseFrameRef::Inline(ref mut v) = frame.mobs {
                        for m in v.iter_mut() {
                            m.template_idx += mob_offset;
                        }
                    }
                }
            }
            self.pools_dirty = true;
        }
        if had_live_particles {
            let disk_part_len = self.pending_disk_particles.len() as u32;
            if disk_part_len > 0 {
                for frame in &mut self.frames {
                    if let ParticleFrameRef::Inline(ref mut v) = frame.particles {
                        for p in v.iter_mut() {
                            p.template_id += disk_part_len;
                        }
                    }
                }
                for pp in &mut self.prev_particle_positions {
                    pp.1 += disk_part_len;
                }
                self.deferred_live_particles.extend(live_particles);
                self.deferred_live_particles.extend(live_deferred);
            } else {
                self.particle_templates = live_particles;
                self.deferred_live_particles = live_deferred;
            }
            self.pools_dirty = true;
        }
    }

    pub fn poll_startup_disk_pools(&mut self, game: &Game<'_>, block_if_pending: bool) {
        if self.startup_pools_resolved {
            return;
        }
        let maybe_pools = if block_if_pending {
            Some(scrub_disk_take_or_load_client_pools())
        } else {
            scrub_disk_try_take_client_pools()
        };
        let Some(opt_pools) = maybe_pools else {
            return;
        };
        self.startup_pools_resolved = true;
        if let Some(pools) = opt_pools {
            self.apply_disk_pools_merged(pools, game.level.seed);
            if let Some(dmax) = self.disk_client_segs.last().map(|s| s.max_tick) {
                self.seed_entity_pool_last_tick_from_disk(dmax);
            }
        }
        self.maybe_seal_client_segment();
    }

    pub fn hydrate_pending_particles_if_needed(&mut self, game: &mut Game<'_>) {
        if !self.pending_disk_particles.is_empty() {
            hydrate_pending_particle_templates(
                game,
                &mut self.pending_disk_particles,
                &mut self.particle_templates,
            );
            if !self.deferred_live_particles.is_empty() {
                self.particle_templates
                    .extend(self.deferred_live_particles.drain(..));
            }
        } else if !self.deferred_live_particles.is_empty() {
            self.particle_templates
                .extend(self.deferred_live_particles.drain(..));
        }
    }

    pub fn maybe_incremental_spill(&mut self, game: &Game<'_>, now: i64) {
        if !scrub_disk_is_open() || !self.startup_pools_resolved {
            return;
        }
        let spilled_count = self
            .frames
            .partition_point(|f| f.game_time <= self.spilled_until_tick);
        let unspilled_count = self.frames.len().saturating_sub(spilled_count);
        if unspilled_count >= RRTL_SEGMENT_TICKS + 20 {
            let _ = self.spill_frames_batch(game, RRTL_SEGMENT_TICKS, false);
        }
        if self.pools_dirty
            && !self.disk_client_segs.is_empty()
            && now.saturating_sub(self.last_pools_save_tick) >= 1200
        {
            scrub_disk_save_client_pools(client_pools_to_disk(self, game));
            self.pools_dirty = false;
            self.last_pools_save_tick = now;
        }
    }

    pub fn spill_frames_batch(&mut self, game: &Game<'_>, max_count: usize, save_pools: bool) -> bool {
        if !scrub_disk_is_open() || max_count == 0 {
            return false;
        }
        self.poll_startup_disk_pools(game, true);
        let mut block_ticks: Vec<DiskClientTickBlocks> = Vec::with_capacity(max_count);
        let mut full_frames: Vec<DiskClientFrame> = Vec::with_capacity(max_count);
        let mut prev_frame: Option<&TickHistoryFrame> = None;
        for f in self.frames.iter().filter(|f| f.game_time > self.spilled_until_tick).take(max_count) {
            let (b, df) = client_frame_to_disk(self, game, f, prev_frame);
            block_ticks.push(b);
            full_frames.push(df);
            prev_frame = Some(f);
        }
        if full_frames.is_empty() {
            return false;
        }
        let min_t = full_frames.first().map(|f| f.game_time).unwrap_or(0);
        let max_t = full_frames.last().map(|f| f.game_time).unwrap_or(min_t);
        let cont_slice = snapshot_hand_continuity_range(min_t, max_t);
        let mut cont: Vec<DiskClientContinuityTick> = Vec::with_capacity(cont_slice.len());
        for (i, c) in cont_slice.iter().enumerate() {
            cont.push(client_cont_to_disk(c, (i > 0).then(|| &cont_slice[i - 1])));
        }
        let blocks = DiskClientSegBlocks {
            min_tick: min_t,
            max_tick: max_t,
            ticks: block_ticks,
        };
        let full = DiskClientSegFull {
            frames: full_frames,
            continuity: cont,
        };
        if scrub_disk_spill_client_segment(min_t, max_t, blocks, full).is_some() {
            self.spilled_until_tick = self.spilled_until_tick.max(max_t);
            self.sync_disk_segs_if_changed();
            if save_pools && (self.pools_dirty || !scrub_disk_has_client_pools()) {
                scrub_disk_save_client_pools(client_pools_to_disk(self, game));
                self.pools_dirty = false;
            }
            true
        } else {
            false
        }
    }

    pub fn flush_client_to_disk(&mut self, game: &Game<'_>) {
        if !scrub_disk_is_open() {
            return;
        }
        self.sync_disk_client_world(game);
        let has_unspilled = self
            .frames
            .iter()
            .any(|f| f.game_time > self.spilled_until_tick);
        if !has_unspilled && !self.pools_dirty {
            return;
        }
        self.poll_startup_disk_pools(game, true);
        let mut spilled_any = false;
        while self.spill_frames_batch(game, RRTL_SEGMENT_TICKS, false) {
            spilled_any = true;
        }
        if self.pools_dirty
            || ((spilled_any || !self.disk_client_segs.is_empty()) && !scrub_disk_has_client_pools())
        {
            scrub_disk_save_client_pools(client_pools_to_disk(self, game));
            self.pools_dirty = false;
            self.last_pools_save_tick = self
                .frames
                .back()
                .map(|f| f.game_time)
                .unwrap_or(game.world.game_time);
        }
    }

    pub fn gc_entity_pool(&mut self) {
        self.sync_disk_segs_if_changed();
        self.evictions_since_gc = 0;
        let has_disk = !self.disk_client_segs.is_empty();
        if let Some((min_t, max_t)) = self.time_range() {
            self.entity_pool.gc_unused(min_t, max_t, &self.frames, has_disk);
        } else {
            self.entity_pool.clear();
        }
    }

    pub fn resolve_particles(&self, pref: &ParticleFrameRef) -> Vec<ParticleTickState> {
        match pref {
            ParticleFrameRef::Inline(v) => v.clone(),
            ParticleFrameRef::RrtlSealed { segment_id, offset } => {
                rrtl_load_particle_frame(*segment_id, *offset)
            }
        }
    }

    pub fn resolve_mobs(&self, mref: &MobPoseFrameRef) -> Vec<MobPoseRecord> {
        match mref {
            MobPoseFrameRef::Inline(v) => v.clone(),
            MobPoseFrameRef::RrtlSealed { segment_id, offset } => {
                rrtl_load_client_mobs_frame(*segment_id, *offset)
            }
        }
    }
}


pub fn empty_client_be_anims() -> Arc<BlockEntityAnims> {
    static E: OnceLock<Arc<BlockEntityAnims>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(BlockEntityAnims::default())))
}

thread_local! {
    static SCRUB_RING: RefCell<ScrubHistoryRing> = RefCell::new(ScrubHistoryRing::new());
}

pub fn with_scrub_ring<R>(f: impl FnOnce(&ScrubHistoryRing) -> R) -> R {
    SCRUB_RING.with(|cell| f(&cell.borrow()))
}

pub fn with_scrub_ring_mut<R>(f: impl FnOnce(&mut ScrubHistoryRing) -> R) -> R {
    SCRUB_RING.with(|cell| f(&mut cell.borrow_mut()))
}

pub fn record_scrub_checkpoint_marker(tick: i64) {
    if !with_state(|st| st.scrub_enabled) {
        return;
    }
    with_scrub_ring_mut(|r| {
        if r.checkpoint_markers.last().copied() != Some(tick) {
            r.checkpoint_markers.push(tick);
            r.pools_dirty = true;
        }
    });
}

pub fn handle_client_chunk_unload(game: &mut Game<'_>, dimension: &str, chunk: [i32; 2]) {
    if !with_state(|st| st.scrub_enabled) {
        return;
    }
    let coord = (chunk[0], chunk[1]);
    let dim = game.dim;
    let now = game.world.game_time;
    let live_fallback = if dimension.is_empty() || dimension == dim.id() {
        game.world.chunks.get(&coord).cloned()
    } else {
        None
    };
    with_scrub_ring_mut(|r| {
        let removed = r.reference_chunks.remove(&coord).or(live_fallback);
        if let Some(chunk_arc) = removed {
            r.superseded_disk_unloaded.remove(&(dim, coord.0, coord.1));
            r.unloaded_chunks.insert((dim, coord.0, coord.1), (now, chunk_arc));
            r.pools_dirty = true;
            if r.unloaded_chunks.len() > MAX_UNLOADED_PREVIEW_CHUNKS {
                if let Some(oldest_key) = r
                    .unloaded_chunks
                    .iter()
                    .min_by_key(|(_, (t, _))| *t)
                    .map(|(&k, _)| k)
                {
                    r.unloaded_chunks.remove(&oldest_key);
                }
            }
        }
    });
}