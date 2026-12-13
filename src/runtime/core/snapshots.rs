use super::super::{
    Dim, ExperienceOrb, FallingBlock, Game, ItemEntity, Mob,
    commands::OtherEntity,
    dragon::{Crystal, Dragon},
    machines::HopperState,
};
use horizon_gameplay::{
    boats::Boat,
    minecarts::Minecart,
    tnt::PrimedTnt,
};
use super::mob_disk_extra::*;
use super::types::*;
use super::ui_snapshot::clear_client_ui_slots;
use horizon_client::{
    advancements::Progress,
    chunk::Chunk,
    containers::BlockEntity,
    cooldowns::Cooldowns,
    effects::EffectInstance,
    entities::{ArmorStand, Cushion, ItemFrame, Painting},
    fast_hash::FxHashMap,
    gamerules::GameRules,
    items::ItemStack,
    recipe_book::Settings as RecipeBookSettings,
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    world::{HealthRules, Weather},
    worldborder::WorldBorder,
};
use horizon_core::{
    geometry::Vec3,
    position::BlockPos,
    random::LevelRandom,
    ticks::ChunkTicks,
};
use horizon_world::{
    attachments::Attachments,
    ground_support::GroundState,
    level::{BlockEventData, MovingPiston},
    nbt::Tag,
    registry::BlockStateId,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
};

#[derive(Clone, Debug)]
pub struct DragonSnapshot {
    pub id: u32,
    pub tag: Tag,
}

impl DragonSnapshot {
    pub fn from_live(d: &Dragon) -> Self {
        Self {
            id: d.id,
            tag: d.rreturn_pack(),
        }
    }

    pub fn to_live(&self, seed: i64) -> Option<Dragon> {
        Dragon::rreturn_unpack(&self.tag, seed)
    }
}

#[derive(Clone)]
pub struct BreathSnapshot {
    pub id: u32,
    pub nbt: Tag,
    pub at: [f64; 3],
    pub motion: [f64; 3],
    pub radius: f32,
    pub age: i32,
    pub duration: i32,
    pub from_dragon: bool,
    pub potion_none: bool,
    pub victims: Vec<(super::super::potions::Victim, i32)>,
}

#[derive(Clone)]
pub struct GuestSnapshot {
    pub uuid: u128,
    pub dimension: String,
    pub position: [f64; 3],
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub on_ground: bool,
    pub ground: GroundState,
    pub game_mode: i32,
    pub previous_game_mode: Option<i32>,
    pub flying: bool,
    pub flying_speed: f32,
    pub allow_flight: bool,
    pub sprinting: bool,
    pub sneaking: bool,
    pub fall_flying: bool,
    pub sleeping: bool,
    pub shoulders: [Option<i32>; 2],
    pub living_flags: i8,
    pub stuck: (i32, i32),
    pub bed: Option<[i32; 3]>,
    pub sleep_timer: u32,
    pub vehicle: Option<u32>,
    pub vehicle_order: i64,
    pub vehicle_good: Option<[f64; 3]>,
    pub spawn: Option<[f64; 3]>,
    pub respawn_elsewhere: Option<(String, [i32; 3], f32, f32, bool)>,
    pub last_death: Option<(String, [i32; 3])>,
    pub health: f32,
    pub absorption: f32,
    pub food: i32,
    pub saturation: f32,
    pub exhaustion: f32,
    pub food_timer: i32,
    pub fire_ticks: i32,
    pub air: i32,
    pub ticks_frozen: i32,
    pub fall_distance: f64,
    pub xp_level: i32,
    pub xp_progress: f32,
    pub xp_total: i32,
    pub xp_seed: i32,
    pub inventory: Vec<Option<ItemStack>>,
    pub armor: [Option<ItemStack>; 4],
    pub offhand: Option<ItemStack>,
    pub carried: Option<ItemStack>,
    pub ender_items: Vec<Option<ItemStack>>,
    pub selected: usize,
    pub craft_grid: [Option<ItemStack>; 4],
    pub craft_result: Option<ItemStack>,
    pub effects: Vec<EffectInstance>,
    pub effects_tick_count: i32,
    pub effects_changes: u32,
    pub shield_cooldown: u32,
    pub cooldowns: Cooldowns,
    pub recipe_book: RecipeBookSettings,
    pub advancements: Progress,
    pub stats: BTreeMap<String, BTreeMap<String, i32>>,
    pub seen_credits: bool,
    pub post_effects: Vec<String>,
    pub attachments: horizon_mod_runtime::attachments::ResidentAttachments,
    pub saved: Option<Tag>,
    pub hook: Option<HookSnapshot>,
    pub motion: Option<horizon_client::motion::PlayerMotion>,
    pub play_continuity: Option<Arc<GuestPlayContinuitySnapshot>>,
}

#[derive(Clone, Debug)]
pub struct HookSnapshot {
    pub id: u32,
    pub position: [f64; 3],
    pub previous: [f64; 3],
    pub velocity: [f64; 3],
    pub rng_state: u64,
    pub nibble: i32,
    pub time_until_lured: i32,
    pub time_until_hooked: i32,
    pub fish_angle: f32,
    pub open_water: bool,
    pub state_bobbing: bool,
}

pub fn extract_active_cooldowns(cooldowns: &Cooldowns) -> Vec<(Arc<str>, i32)> {
    let mut cl = cooldowns.clone();
    let mut out = Vec::new();
    let mut ticks = 0i32;
    while !cl.is_empty() && ticks < 72_000 {
        ticks += 1;
        for group in cl.tick() {
            out.push((group, ticks));
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct TridentSnapshot {
    pub join: horizon_client::join_seq::JoinSeq,
    pub id: u32,
    pub nbt: Tag,
    pub previous: Vec3,
    pub in_ground_time: i32,
    pub no_physics: bool,
    pub owner: u32,
    pub guest: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct RocketSnapshot {
    pub id: u32,
    pub nbt: Tag,
    pub attached: bool,
    pub guest: Option<u32>,
    pub owner: Option<horizon_client::mobs::Who>,
    pub attached_to: Option<u32>,
}

#[derive(Clone)]
pub struct LevelSnapshot {
    pub chunks: Arc<FxHashMap<(i32, i32), Arc<Chunk>>>,
    pub chunks_touch_cursor: Option<(u64, u64)>,
    pub block_entities: Arc<HashMap<(i32, i32, i32), BlockEntity>>,
    pub block_entity_ticker_order: Vec<(i32, i32, i32)>,
    pub block_entity_asleep: Vec<(i32, i32, i32)>,
    pub block_names: Arc<FxHashMap<(i32, i32, i32), Tag>>,
    pub be_attachments: Vec<((i32, i32, i32), Attachments)>,
    pub world_attachments: Attachments,
    pub chest_openers: Vec<((i32, i32, i32), (i32, f64))>,
    pub border: WorldBorder,
    pub shulker_anims: Vec<([i32; 3], horizon_client::block_entity_anim::Shulker)>,
    pub gateway_anims: Vec<([i32; 3], horizon_client::block_entity_anim::EndGateway)>,
    pub fangs: Arc<ResidentList<super::super::fangs::Fangs>>,
    pub ominous_spawners: Vec<(u32, Tag)>,
    pub portals_entities: HashMap<u32, horizon_client::nether_portal::PortalState>,
    pub lectern_pulses: Vec<((i32, i32, i32), i32)>,
    pub lid_openers: HashMap<(i32, i32, i32), i32>,
    pub inhabited: Arc<FxHashMap<(i32, i32), i64>>,
    pub end_clock: i64,
    pub random: LevelRandom,
    pub forced_chunks: HashSet<(i32, i32)>,
    pub chunk_ticks: Arc<HashMap<(i32, i32), (ChunkTicks, ChunkTicks)>>,
    pub random_tick_value: i32,
    pub comparator_outputs: HashMap<BlockPos, i32>,
    pub torch_toggles: Vec<(BlockPos, i64)>,
    pub moving_pistons: Vec<(BlockPos, MovingPiston)>,
    pub piston_pushes: Vec<(BlockPos, MovingPiston, f32)>,
    pub block_events: VecDeque<BlockEventData>,
    pub hoppers: HashMap<(i32, i32, i32), HopperState>,
    pub mobs: Arc<JoinList<Mob>>,
    pub dropped: Arc<JoinList<ItemEntity>>,
    pub orbs: Arc<JoinList<ExperienceOrb>>,
    pub projectiles: Arc<JoinList<horizon_client::projectiles::Projectile, false>>,
    pub boats: Arc<JoinList<Boat, false>>,
    pub carts: Arc<JoinList<Minecart, false>>,
    pub tnts: Arc<JoinList<PrimedTnt>>,
    pub falling: Arc<JoinList<FallingBlock, false>>,
    pub paintings: Arc<JoinList<Painting>>,
    pub item_frames: Arc<JoinList<ItemFrame>>,
    pub armor_stands: Arc<JoinList<ArmorStand>>,
    pub cushions: Arc<JoinList<Cushion>>,
    pub others: Arc<ResidentList<OtherEntity>>,
    pub crystals: Arc<JoinList<Crystal>>,
    pub join_stamps: [Option<ListStamp>; 13],
    pub has_playing_jukebox: bool,
    pub dragon: Option<DragonSnapshot>,
    pub tridents: Vec<TridentSnapshot>,
    pub rockets: Vec<RocketSnapshot>,
    pub breath_clouds: Vec<BreathSnapshot>,
    pub thrown_potions: ThrownPotionsSnapshot,
    pub knot_ids: HashMap<[i32; 3], u32>,
    pub persist_uuids: HashMap<u32, [i32; 4]>,
    pub persist_raw: HashMap<u32, Tag>,
    pub persist_passenger_slots: HashMap<u32, Vec<super::super::persist::PassengerSlot>>,
    pub raids_dat: Option<Vec<u8>>,
    pub raids_mem: Option<Raids>,
    pub raid_runtime: RaidRuntimeSnapshot,
    pub last_hurt_by_player: HashMap<u32, super::super::combat::PlayerCredit>,
    pub love_cause: HashMap<u32, Option<u32>>,
    pub died: HashSet<u32>,
}

#[derive(Clone)]
pub struct TimelineSnapshot {
    pub anchor_ids: HashSet<u128>,
    pub policy: RollbackPolicy,
    pub game_time: i64,
    pub day_time: i64,
    pub weather: Weather,
    pub health_rules: HealthRules,
    pub rules: Arc<GameRules>,
    pub border: WorldBorder,
    pub bossbars: Tag,
    pub sculk_tracker: WardenSpawnTracker,
    pub sculk_darkness: (f32, f32),
    pub dragon_fight_dat: Option<Vec<u8>>,
    pub fight_tag: Option<Tag>,
    pub trader_dat: Option<Vec<u8>>,
    pub trader_tag: Option<Tag>,
    pub rand_sequences: Arc<horizon_client::random_sequences::RandomSequences>,
    pub region_files: HashSet<PathBuf>,
    pub difficulty: u8,
    pub difficulty_locked: bool,
    pub clock_rate: f32,
    pub clock_frozen: bool,
    pub time_rate: f32,
    pub time_partial: f32,
    pub time_paused: bool,
    pub command_clocks: BTreeMap<String, (i64, super::super::chat::WorldClock)>,
    pub world_spawn: Option<[i32; 3]>,
    pub world_spawn_angle: [f32; 2],
    pub next_entity: u32,
    pub ticked_entities_through: u32,
    pub ordered_state: OrderedStateSnapshot,
    pub cat_tick: i32,
    pub phantom_tick: i32,
    pub patrol_next_tick: i32,
    pub trader_tick_delay: i32,
    pub trader_dirty: bool,
    pub village_siege: VillageSiegeSnapshot,
    pub player_extra: Option<Tag>,
    pub shoulder_time: HashMap<[i32; 4], i64>,
    pub fangs: Arc<ResidentList<super::super::fangs::Fangs>>,
    pub ominous_spawners: Vec<(u32, Tag)>,
    pub portals_entities: HashMap<u32, horizon_client::nether_portal::PortalState>,
    pub end_gateway_cooldowns: HashMap<u32, i32>,
    pub lectern_pulses: Vec<((i32, i32, i32), i32)>,
    pub player_beds: Vec<(Dim, [i32; 3])>,
    pub sleep_seen: (i64, i64),
    pub lead_killers: HashMap<u32, (u128, Dim)>,
    pub lid_openers: HashMap<(i32, i32, i32), i32>,
    pub entity_attachments: FxHashMap<u32, Attachments>,
    pub player_attachments: horizon_mod_runtime::attachments::ResidentAttachments,
    pub guest_attachments: HashMap<u128, Attachments>,
    pub scheduled_events: Vec<super::super::functions::Scheduled>,
    pub scoreboard: Arc<Scoreboard>,
    pub command_storage: Option<Arc<CommandStorage>>,
    pub stopwatches_elapsed: Option<BTreeMap<String, i64>>,
    pub sound_seed_state: Option<u64>,
    pub det_rng_uniquifier: i64,
    pub cmd_post_effects: Vec<String>,
    pub guests: HashMap<u128, GuestSnapshot>,
    pub offline_player_data: Arc<HashMap<PathBuf, Vec<u8>>>,
    pub levels: HashMap<Dim, LevelSnapshot>,
    pub mob_players: FxHashMap<u32, u32>,
    pub disk_restored: bool,
    pub disk_unload_epoch: u64,
    pub disk_mutation_epoch: u64,
    pub client_using: Option<(usize, u32)>,
    pub client_use_duration: i32,
    pub client_use_ticks_set: bool,
    pub client_crossbow_sounds: [bool; 2],
    pub custom_states: Option<Arc<BTreeMap<String, Vec<u8>>>>,
}

#[derive(Clone)]
pub struct ClientBlockSnapshot {
    pub dim: Dim,
    pub chunks: Arc<FxHashMap<(i32, i32), Arc<Chunk>>>,
    pub changed_hint: Option<Arc<Vec<(i32, i32)>>>,
    pub removed_hint: Option<Arc<Vec<(i32, i32)>>>,
}

static CLIENT_SNAPSHOT: OnceLock<RwLock<Option<Arc<ClientBlockSnapshot>>>> = OnceLock::new();
static CLIENT_SLOTS: OnceLock<RwLock<FxHashMap<String, Arc<ClientBlockSnapshot>>>> =
    OnceLock::new();

fn client_snapshot_lock() -> &'static RwLock<Option<Arc<ClientBlockSnapshot>>> {
    CLIENT_SNAPSHOT.get_or_init(|| RwLock::new(None))
}

fn client_slots_lock() -> &'static RwLock<FxHashMap<String, Arc<ClientBlockSnapshot>>> {
    CLIENT_SLOTS.get_or_init(|| RwLock::new(FxHashMap::default()))
}

pub fn get_client_snapshot_clone() -> Option<Arc<ClientBlockSnapshot>> {
    let lock = client_snapshot_lock().read().ok()?;
    lock.as_ref().map(Arc::clone)
}

pub fn set_client_snapshot(snap: Option<Arc<ClientBlockSnapshot>>) {
    if let Ok(mut lock) = client_snapshot_lock().write() {
        *lock = snap;
    }
}

pub fn get_client_slot_snapshot_clone(slot: &str) -> Option<Arc<ClientBlockSnapshot>> {
    if slot == "default" {
        return get_client_snapshot_clone();
    }
    let lock = client_slots_lock().read().ok()?;
    lock.get(slot).map(Arc::clone)
}

pub fn set_client_slot_snapshot(slot: &str, snap: Arc<ClientBlockSnapshot>) {
    if slot == "default" {
        set_client_snapshot(Some(snap));
        return;
    }
    if let Ok(mut lock) = client_slots_lock().write() {
        lock.insert(slot.to_owned(), snap);
    }
}

static CLIENT_CURSOR_GENERATION: AtomicU64 = AtomicU64::new(0);

std::thread_local! {
    static CLIENT_F6_CURSOR: RefCell<HashMap<String, (u64, Dim, ((u64, u64), u64))>> = RefCell::new(HashMap::new());
}

pub fn record_client_slot_cursor(slot: &str, dim: Dim, cursor: ((u64, u64), u64)) {
    let epoch_gen = CLIENT_CURSOR_GENERATION.load(Ordering::Acquire);
    CLIENT_F6_CURSOR.with(|c| {
        c.borrow_mut().insert(slot.to_owned(), (epoch_gen, dim, cursor));
    });
}

pub fn get_client_slot_cursor(slot: &str, dim: Dim) -> Option<((u64, u64), u64)> {
    let epoch_gen = CLIENT_CURSOR_GENERATION.load(Ordering::Acquire);
    CLIENT_F6_CURSOR.with(|c| {
        c.borrow()
            .get(slot)
            .and_then(|&(g, d, cur)| (g == epoch_gen && d == dim).then_some(cur))
    })
}

use std::sync::atomic::{AtomicU64, Ordering};

pub static ROLLBACK_EPOCH: AtomicU64 = AtomicU64::new(0);

pub fn bump_rollback_epoch() {
    ROLLBACK_EPOCH.fetch_add(1, Ordering::SeqCst);
}

pub fn get_rollback_epoch() -> u64 {
    ROLLBACK_EPOCH.load(Ordering::SeqCst)
}

std::thread_local! {
    static CLIENT_LAST_EPOCH: RefCell<u64> = const { RefCell::new(0) };
}

pub fn sync_client_epoch() {
    CLIENT_LAST_EPOCH.with(|cell| *cell.borrow_mut() = get_rollback_epoch());
}

pub fn client_epoch_needs_sync() -> bool {
    let current_epoch = get_rollback_epoch();
    CLIENT_LAST_EPOCH.with(|cell| {
        let mut last = cell.borrow_mut();
        if *last != current_epoch {
            *last = current_epoch;
            true
        } else {
            false
        }
    })
}

pub fn clear_client_snapshots() {
    CLIENT_CURSOR_GENERATION.fetch_add(1, Ordering::Release);
    set_client_snapshot(None);
    if let Ok(mut lock) = client_slots_lock().write() {
        lock.clear();
    }
    CLIENT_F6_CURSOR.with(|c| c.borrow_mut().clear());
    clear_client_ui_slots();
}

pub fn delete_client_slot_snapshot(slot: &str) {
    CLIENT_CURSOR_GENERATION.fetch_add(1, Ordering::Release);
    if slot == "default" {
        set_client_snapshot(None);
    } else if let Ok(mut lock) = client_slots_lock().write() {
        lock.remove(slot);
    }
    CLIENT_F6_CURSOR.with(|c| c.borrow_mut().remove(slot));
}

#[derive(Default)]
pub struct CaptureDimCowCache {
    pub chunks: Option<Arc<FxHashMap<(i32, i32), Arc<Chunk>>>>,
    pub chunk_cursor: Option<(u64, u64)>,
    pub mobs: Option<(ListStamp, Arc<JoinList<Mob>>)>,
    pub dropped: Option<(ListStamp, Arc<JoinList<ItemEntity>>)>,
    pub orbs: Option<(ListStamp, Arc<JoinList<ExperienceOrb>>)>,
    pub projectiles:
        Option<(ListStamp, Arc<JoinList<horizon_client::projectiles::Projectile, false>>)>,
    pub boats: Option<(ListStamp, Arc<JoinList<Boat, false>>)>,
    pub carts: Option<(ListStamp, Arc<JoinList<Minecart, false>>)>,
    pub tnts: Option<(ListStamp, Arc<JoinList<PrimedTnt>>)>,
    pub falling: Option<(ListStamp, Arc<JoinList<FallingBlock, false>>)>,
    pub paintings: Option<(ListStamp, Arc<JoinList<Painting>>)>,
    pub item_frames: Option<(ListStamp, Arc<JoinList<ItemFrame>>)>,
    pub armor_stands: Option<(ListStamp, Arc<JoinList<ArmorStand>>)>,
    pub cushions: Option<(ListStamp, Arc<JoinList<Cushion>>)>,
    pub crystals: Option<(ListStamp, Arc<JoinList<Crystal>>)>,
}

#[derive(Default)]
pub struct RestoreDimCowCache {
    pub last_snap_chunks_ptr: usize,
    pub chunk_cursor: Option<(u64, u64)>,
    pub join_stamps: [Option<(usize, ListStamp)>; 13],
}

std::thread_local! {
    pub static CAPTURE_COW_CACHE: RefCell<HashMap<Dim, CaptureDimCowCache>> =
        RefCell::new(HashMap::new());
    pub static RESTORE_COW_CACHE: RefCell<HashMap<Dim, RestoreDimCowCache>> =
        RefCell::new(HashMap::new());
    static EMPTY_BES_ARC: Arc<HashMap<(i32, i32, i32), BlockEntity>> =
        Arc::new(HashMap::new());
    static EMPTY_BNAMES_ARC: Arc<FxHashMap<(i32, i32, i32), Tag>> =
        Arc::new(FxHashMap::default());
    static EMPTY_INHABITED_ARC: Arc<FxHashMap<(i32, i32), i64>> =
        Arc::new(FxHashMap::default());
    static EMPTY_TICKS_ARC: Arc<HashMap<(i32, i32), (ChunkTicks, ChunkTicks)>> =
        Arc::new(HashMap::new());
    static EMPTY_OFFLINE_FILES_ARC: Arc<HashMap<PathBuf, Vec<u8>>> =
        Arc::new(HashMap::new());
}

pub fn empty_bes_arc() -> Arc<HashMap<(i32, i32, i32), BlockEntity>> {
    EMPTY_BES_ARC.with(Arc::clone)
}

pub fn empty_block_names_arc() -> Arc<FxHashMap<(i32, i32, i32), Tag>> {
    EMPTY_BNAMES_ARC.with(Arc::clone)
}

pub fn empty_inhabited_arc() -> Arc<FxHashMap<(i32, i32), i64>> {
    EMPTY_INHABITED_ARC.with(Arc::clone)
}

pub fn empty_chunk_ticks_arc() -> Arc<HashMap<(i32, i32), (ChunkTicks, ChunkTicks)>> {
    EMPTY_TICKS_ARC.with(Arc::clone)
}

pub fn empty_offline_files_arc() -> Arc<HashMap<PathBuf, Vec<u8>>> {
    EMPTY_OFFLINE_FILES_ARC.with(Arc::clone)
}

pub fn clear_cow_runtime_caches() {
    CAPTURE_COW_CACHE.with(|c| c.borrow_mut().clear());
    RESTORE_COW_CACHE.with(|c| c.borrow_mut().clear());
}

std::thread_local! {
    pub static SNAPSHOT: RefCell<Option<Arc<TimelineSnapshot>>> = const { RefCell::new(None) };
    pub static SLOTS: RefCell<HashMap<String, Arc<TimelineSnapshot>>> = RefCell::new(HashMap::new());
}

pub fn get_snapshot_clone() -> Option<Arc<TimelineSnapshot>> {
    SNAPSHOT.with(|cell| cell.borrow().as_ref().map(Arc::clone))
}

pub fn set_snapshot(snap: Option<Arc<TimelineSnapshot>>) {
    SNAPSHOT.with(|cell| *cell.borrow_mut() = snap);
}

pub fn clear_snapshot() {
    SNAPSHOT.with(|cell| *cell.borrow_mut() = None);
}

pub fn clear_all_slots() {
    clear_snapshot();
    SLOTS.with(|cell| cell.borrow_mut().clear());
    clear_cow_runtime_caches();
}

pub fn get_slot_snapshot_clone(slot: &str) -> Option<Arc<TimelineSnapshot>> {
    if slot == "default" {
        return get_snapshot_clone();
    }
    SLOTS.with(|cell| cell.borrow().get(slot).map(Arc::clone))
}

pub fn set_slot_snapshot(slot: &str, snap: Arc<TimelineSnapshot>) {
    if slot == "default" {
        set_snapshot(Some(snap));
        return;
    }
    SLOTS.with(|cell| {
        cell.borrow_mut().insert(slot.to_owned(), snap);
    });
}

pub fn list_memory_slots() -> Vec<String> {
    SLOTS.with(|cell| cell.borrow().keys().cloned().collect())
}

pub fn delete_slot_snapshot(slot: &str) -> bool {
    if slot == "default" {
        let existed = SNAPSHOT.with(|cell| cell.borrow().is_some());
        clear_snapshot();
        return existed;
    }
    SLOTS.with(|cell| cell.borrow_mut().remove(slot).is_some())
}

std::thread_local! {
    static SESSION_HIGH_ENTITY_ID: RefCell<u32> = const { RefCell::new(0) };
    static DIM_HIGH_ENTITY_ID: RefCell<HashMap<Dim, u32>> = RefCell::new(HashMap::new());
}

pub fn observe_session_entity_ids(game: &Game<'_>) {
    let mut hi = game.next_entity;
    if let Some(host) = &game.lan {
        for g in host.hub.guests.as_slice() {
            if g.entity_id >= 0 {
                hi = hi.max(g.entity_id as u32);
            }
        }
    }
    SESSION_HIGH_ENTITY_ID.with(|cell| {
        let mut cur = cell.borrow_mut();
        if hi > *cur {
            *cur = hi;
        }
    });
    DIM_HIGH_ENTITY_ID.with(|cell| {
        let mut map = cell.borrow_mut();
        let entry = map.entry(game.dim).or_insert(0);
        if hi > *entry {
            *entry = hi;
        }
    });
}

pub fn session_entity_ceiling() -> u32 {
    SESSION_HIGH_ENTITY_ID.with(|cell| *cell.borrow())
}

pub fn other_dims_entity_ceiling(target_dim: Dim) -> u32 {
    DIM_HIGH_ENTITY_ID.with(|cell| {
        cell.borrow()
            .iter()
            .filter(|&(&dim, _)| dim != target_dim)
            .map(|(_, &hi)| hi)
            .max()
            .unwrap_or(0)
    })
}

pub fn bump_session_entity_ceiling(hi: u32, dim: Dim) {
    SESSION_HIGH_ENTITY_ID.with(|cell| {
        let mut cur = cell.borrow_mut();
        if hi > *cur {
            *cur = hi;
        }
    });
    DIM_HIGH_ENTITY_ID.with(|cell| {
        let mut map = cell.borrow_mut();
        let entry = map.entry(dim).or_insert(0);
        if hi > *entry {
            *entry = hi;
        }
    });
}

pub fn clear_session_entity_ids() {
    SESSION_HIGH_ENTITY_ID.with(|cell| *cell.borrow_mut() = 0);
    DIM_HIGH_ENTITY_ID.with(|cell| cell.borrow_mut().clear());
}