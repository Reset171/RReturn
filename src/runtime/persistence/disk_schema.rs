use super::policy::RollbackPolicy;
use super::snapshots::{DiskItemExtra, DiskMobExtra, HookSnapshot};
use super::ui_snapshot::{ChatMessageSnapshot, ClientUiSnapshot, UiScreenKind};
use horizon_client::{
    effects::SavedEffect,
    items::ItemStack,
    save::{item_from_nbt, item_to_nbt},
    world::HealthRules,
};
use horizon_core::{
    geometry::Direction,
    nbt::{self, Limits as NbtLimits},
};
use horizon_world::{food::Difficulty, level::MovingPiston, registry::BlockStateId};
use std::collections::BTreeMap;

pub fn item_to_raw_nbt(stack: &Option<ItemStack>) -> Option<Vec<u8>> {
    let s = stack.as_ref()?;
    let tag = item_to_nbt(s);
    nbt::write_network(&tag, NbtLimits::saved()).ok()
}

pub fn item_from_raw_nbt(raw: &Option<Vec<u8>>) -> Option<ItemStack> {
    let bytes = raw.as_deref()?;
    let (tag, _) = nbt::read_network(bytes, NbtLimits::saved()).ok()?;
    item_from_nbt(&tag)
}

pub fn items_to_raw_nbt(items: &[Option<ItemStack>]) -> Vec<Option<Vec<u8>>> {
    items.iter().map(item_to_raw_nbt).collect()
}

pub fn items_from_raw_nbt(raw: &[Option<Vec<u8>>]) -> Vec<Option<ItemStack>> {
    raw.iter().map(item_from_raw_nbt).collect()
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskPolicy {
    pub blocks: bool,
    pub biomes: bool,
    pub block_entities: bool,
    pub block_ticks: bool,
    pub fluid_ticks: bool,
    pub block_events: bool,
    pub entities_presence: bool,
    pub dropped_items: bool,
    pub experience_orbs: bool,
    pub player_position: bool,
    pub player_motion: bool,
    pub player_health: bool,
    pub player_hunger: bool,
    pub player_experience: bool,
    pub player_inventory: bool,
    pub player_ender_chest: bool,
    pub player_potion_effects: bool,
    pub player_cooldowns: bool,
    pub player_abilities: bool,
    pub player_recipe_book: bool,
    pub player_spawn_point: bool,
    pub player_stats: bool,
    pub reset_new_player_inventory: bool,
    pub world_time: bool,
    pub world_weather: bool,
    pub world_raids: bool,
    pub world_dragon_fight: bool,
    pub world_scoreboard: bool,
    pub world_level_rng: bool,
    pub world_difficulty: bool,
    pub world_spawn: bool,
    pub server_bossbars: bool,
    pub server_forced_chunks: bool,
    pub server_world_border: bool,
    pub server_game_rules: bool,
}

impl From<RollbackPolicy> for DiskPolicy {
    fn from(p: RollbackPolicy) -> Self {
        Self {
            blocks: p.blocks,
            biomes: p.biomes,
            block_entities: p.block_entities,
            block_ticks: p.block_ticks,
            fluid_ticks: p.fluid_ticks,
            block_events: p.block_events,
            entities_presence: p.entities_presence,
            dropped_items: p.dropped_items,
            experience_orbs: p.experience_orbs,
            player_position: p.player_position,
            player_motion: p.player_motion,
            player_health: p.player_health,
            player_hunger: p.player_hunger,
            player_experience: p.player_experience,
            player_inventory: p.player_inventory,
            player_ender_chest: p.player_ender_chest,
            player_potion_effects: p.player_potion_effects,
            player_cooldowns: p.player_cooldowns,
            player_abilities: p.player_abilities,
            player_recipe_book: p.player_recipe_book,
            player_spawn_point: p.player_spawn_point,
            player_stats: p.player_stats,
            reset_new_player_inventory: p.reset_new_player_inventory,
            world_time: p.world_time,
            world_weather: p.world_weather,
            world_raids: p.world_raids,
            world_dragon_fight: p.world_dragon_fight,
            world_scoreboard: p.world_scoreboard,
            world_level_rng: p.world_level_rng,
            world_difficulty: p.world_difficulty,
            world_spawn: p.world_spawn,
            server_bossbars: p.server_bossbars,
            server_forced_chunks: p.server_forced_chunks,
            server_world_border: p.server_world_border,
            server_game_rules: p.server_game_rules,
        }
    }
}

impl From<DiskPolicy> for RollbackPolicy {
    fn from(p: DiskPolicy) -> Self {
        Self {
            blocks: p.blocks,
            biomes: p.biomes,
            block_entities: p.block_entities,
            block_ticks: p.block_ticks,
            fluid_ticks: p.fluid_ticks,
            block_events: p.block_events,
            entities_presence: p.entities_presence,
            dropped_items: p.dropped_items,
            experience_orbs: p.experience_orbs,
            player_position: p.player_position,
            player_motion: p.player_motion,
            player_health: p.player_health,
            player_hunger: p.player_hunger,
            player_experience: p.player_experience,
            player_inventory: p.player_inventory,
            player_ender_chest: p.player_ender_chest,
            player_potion_effects: p.player_potion_effects,
            player_cooldowns: p.player_cooldowns,
            player_abilities: p.player_abilities,
            player_recipe_book: p.player_recipe_book,
            player_spawn_point: p.player_spawn_point,
            player_stats: p.player_stats,
            reset_new_player_inventory: p.reset_new_player_inventory,
            world_time: p.world_time,
            world_weather: p.world_weather,
            world_raids: p.world_raids,
            world_dragon_fight: p.world_dragon_fight,
            world_scoreboard: p.world_scoreboard,
            world_level_rng: p.world_level_rng,
            world_difficulty: p.world_difficulty,
            world_spawn: p.world_spawn,
            server_bossbars: p.server_bossbars,
            server_forced_chunks: p.server_forced_chunks,
            server_world_border: p.server_world_border,
            server_game_rules: p.server_game_rules,
        }
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskHealthRules {
    pub natural_regeneration: bool,
    pub drowning_damage: bool,
    pub fall_damage: bool,
    pub fire_damage: bool,
    pub freeze_damage: bool,
}

impl DiskHealthRules {
    pub fn from_live(hr: HealthRules) -> Self {
        Self {
            natural_regeneration: hr.natural_regeneration,
            drowning_damage: hr.drowning_damage,
            fall_damage: hr.fall_damage,
            fire_damage: hr.fire_damage,
            freeze_damage: hr.freeze_damage,
        }
    }

    pub fn to_live(self, difficulty: u8) -> HealthRules {
        let diff_enum = match difficulty {
            0 => Difficulty::Peaceful,
            1 => Difficulty::Easy,
            3 => Difficulty::Hard,
            _ => Difficulty::Normal,
        };
        HealthRules {
            difficulty: diff_enum,
            natural_regeneration: self.natural_regeneration,
            drowning_damage: self.drowning_damage,
            fall_damage: self.fall_damage,
            fire_damage: self.fire_damage,
            freeze_damage: self.freeze_damage,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskVillageSiege {
    pub tonight: bool,
    pub set_up: bool,
    pub zombies_to_spawn: i32,
    pub next_spawn_time: i32,
    pub spot: [i32; 3],
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskSavedEffect {
    pub id: String,
    pub duration: i32,
    pub amplifier: i32,
    pub ambient: bool,
    pub particles: bool,
    pub icon: bool,
    pub hidden: Option<Box<DiskSavedEffect>>,
}

impl DiskSavedEffect {
    pub fn from_live(e: &SavedEffect) -> Self {
        Self {
            id: e.id.clone(),
            duration: e.duration,
            amplifier: e.amplifier,
            ambient: e.ambient,
            particles: e.particles,
            icon: e.icon,
            hidden: e.hidden.as_deref().map(|h| Box::new(Self::from_live(h))),
        }
    }

    pub fn to_live(&self) -> SavedEffect {
        SavedEffect {
            id: self.id.clone(),
            duration: self.duration,
            amplifier: self.amplifier,
            ambient: self.ambient,
            particles: self.particles,
            icon: self.icon,
            hidden: self.hidden.as_deref().map(|h| Box::new(h.to_live())),
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskHookMeta {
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

impl From<&HookSnapshot> for DiskHookMeta {
    fn from(h: &HookSnapshot) -> Self {
        Self {
            id: h.id,
            position: h.position,
            previous: h.previous,
            velocity: h.velocity,
            rng_state: h.rng_state,
            nibble: h.nibble,
            time_until_lured: h.time_until_lured,
            time_until_hooked: h.time_until_hooked,
            fish_angle: h.fish_angle,
            open_water: h.open_water,
            state_bobbing: h.state_bobbing,
        }
    }
}

impl From<DiskHookMeta> for HookSnapshot {
    fn from(h: DiskHookMeta) -> Self {
        Self {
            id: h.id,
            position: h.position,
            previous: h.previous,
            velocity: h.velocity,
            rng_state: h.rng_state,
            nibble: h.nibble,
            time_until_lured: h.time_until_lured,
            time_until_hooked: h.time_until_hooked,
            fish_angle: h.fish_angle,
            open_water: h.open_water,
            state_bobbing: h.state_bobbing,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskGuestMeta {
    pub uuid: u128,
    pub dimension: String,
    pub position: [f64; 3],
    pub velocity: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub on_ground: bool,
    pub ground_horizontal_collision: bool,
    pub ground_no_blocks: bool,
    pub supporting_block: Option<[i32; 3]>,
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
    pub selected: u32,
    pub inventory: Vec<Option<Vec<u8>>>,
    pub armor: [Option<Vec<u8>>; 4],
    pub offhand: Option<Vec<u8>>,
    pub carried: Option<Vec<u8>>,
    pub craft_grid: [Option<Vec<u8>>; 4],
    pub craft_result: Option<Vec<u8>>,
    pub ender_items: Vec<Option<Vec<u8>>>,
    pub shield_cooldown: u32,
    pub cooldowns: Vec<(String, i32)>,
    pub seen_credits: bool,
    pub post_effects: Vec<String>,
    pub effects: Vec<DiskSavedEffect>,
    pub effects_tick_count: i32,
    pub effects_changes: u32,
    pub advancements: BTreeMap<String, BTreeMap<String, String>>,
    pub stats: BTreeMap<String, BTreeMap<String, i32>>,
    pub hook: Option<DiskHookMeta>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskCoreMeta {
    pub slot: String,
    pub saved_at_unix: u64,
    pub game_time: i64,
    pub day_time: i64,
    pub difficulty: u8,
    pub difficulty_locked: bool,
    pub clock_rate: f32,
    pub clock_frozen: bool,
    pub time_rate: f32,
    pub time_partial: f32,
    pub time_paused: bool,
    pub command_clocks: Vec<(String, i64, f32, f32, bool)>,
    pub world_spawn: Option<[i32; 3]>,
    pub world_spawn_angle: [f32; 2],
    pub next_entity: u32,
    pub ticked_entities_through: u32,
    pub cat_tick: i32,
    pub phantom_tick: i32,
    pub patrol_next_tick: i32,
    pub trader_tick_delay: i32,
    pub trader_dirty: bool,
    pub village_siege: DiskVillageSiege,
    pub shoulder_time: Vec<([i32; 4], i64)>,
    pub portals_entities: Vec<(u32, i32)>,
    pub end_gateways: Vec<(u32, i32)>,
    pub lectern_pulses: Vec<([i32; 3], i32)>,
    pub player_beds: Vec<(String, [i32; 3])>,
    pub lid_openers: Vec<([i32; 3], i32)>,
    pub scheduled_events: Vec<(String, i64, u64)>,
    pub sleep_seen: (i64, i64),
    pub sound_seed_state: Option<u64>,
    pub det_rng_uniquifier: i64,
    pub cmd_post_effects: Vec<String>,
    pub sculk_darkness: (f32, f32),
    pub health_rules: DiskHealthRules,
    pub policy: DiskPolicy,
    pub anchor_ids: Vec<u128>,
    pub region_files: Vec<String>,
    pub lead_killers: Vec<(u32, u128, String)>,
    pub mob_players: Vec<(u32, u32)>,
    pub guests: Vec<DiskGuestMeta>,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskMovingPiston {
    pub moved_state: u32,
    pub direction: u8,
    pub extending: bool,
    pub source: bool,
    pub progress: f32,
    pub progress_o: f32,
    pub last_ticked: i64,
    pub death_ticks: i32,
    pub id: u64,
}

impl DiskMovingPiston {
    pub fn from_live(p: &MovingPiston) -> Self {
        let direction = match p.direction {
            Direction::Down => 0,
            Direction::Up => 1,
            Direction::North => 2,
            Direction::South => 3,
            Direction::West => 4,
            Direction::East => 5,
        };
        Self {
            moved_state: p.moved_state.0,
            direction,
            extending: p.extending,
            source: p.source,
            progress: p.progress,
            progress_o: p.progress_o,
            last_ticked: p.last_ticked,
            death_ticks: p.death_ticks,
            id: p.id,
        }
    }

    pub fn to_live(self) -> MovingPiston {
        let direction = match self.direction {
            0 => Direction::Down,
            1 => Direction::Up,
            2 => Direction::North,
            3 => Direction::South,
            4 => Direction::West,
            _ => Direction::East,
        };
        MovingPiston {
            moved_state: BlockStateId(self.moved_state),
            direction,
            extending: self.extending,
            source: self.source,
            progress: self.progress,
            progress_o: self.progress_o,
            last_ticked: self.last_ticked,
            death_ticks: self.death_ticks,
            id: self.id,
        }
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskSavedTick {
    pub kind: u32,
    pub pos: [i32; 3],
    pub delay: i32,
    pub priority: i8,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskQueuedTick {
    pub kind: u32,
    pub pos: [i32; 3],
    pub trigger_tick: i64,
    pub priority: i8,
    pub sub_tick_order: i64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskChunkTicksEntry {
    pub cx: i32,
    pub cz: i32,
    pub pending: Vec<DiskSavedTick>,
    pub queued: Vec<DiskQueuedTick>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskRaidRuntime {
    pub present: bool,
    pub loaded: bool,
    pub omen_loaded: bool,
    pub omen_position: Option<[i32; 3]>,
    pub unseeded: Option<Vec<(i32, u32)>>,
    pub bar_hurts: Vec<(i32, u64)>,
    pub homes: Vec<(i32, i64, Vec<[i32; 3]>)>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskMobRtEntry {
    pub id: u32,
    pub age: u32,
    pub invulnerable: i32,
    pub last_hurt_bits: u32,
    pub swell: i32,
    pub previous_swell: i32,
    pub ambient_timer: i32,
    pub rng_state: u64,
    pub rng_gaussian_bits: Option<u64>,
    pub anger: i32,
    pub anger_end: i64,
    pub anger_stamp: Option<(i32, u32)>,
    pub counter: i32,
    pub counter2: i32,
    pub anim_ticks: i32,
    pub egg_time: i32,
    pub flag: bool,
    pub flag2: bool,
    pub vector_bits: [u64; 3],
    pub ints: [i32; 6],
    pub body_adopted: bool,
    pub extra: Option<DiskMobExtra>,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskItemRtEntry {
    pub id: u32,
    pub ticks: u32,
    pub bob_offset_bits: u32,
    pub rng_state: u64,
    pub rng_gaussian_bits: Option<u64>,
    pub extra: Option<DiskItemExtra>,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskTntEntry {
    pub id: u32,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub fuse: i32,
    pub power: f32,
    pub no_gravity: bool,
    pub on_ground: bool,
    pub fall_distance: f64,
    pub rot: [f32; 2],
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskFallingEntry {
    pub id: u32,
    pub state: u32,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub age: i32,
    pub no_gravity: bool,
    pub drop_item: bool,
    pub on_ground: bool,
    pub fall_distance: f64,
    pub rot: [f32; 2],
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskProjectileEntry {
    pub id: u32,
    pub kind: String,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub age: u32,
    pub stuck: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskLevelMeta {
    pub dim_id: String,
    pub loaded_chunks: Vec<(i32, i32)>,
    pub level_rng: u64,
    pub level_rng_gaussian: Option<u64>,
    pub random_tick_value: i32,
    pub end_clock: i64,
    pub comparator_outputs: Vec<([i32; 3], i32)>,
    pub torch_toggles: Vec<([i32; 3], i64)>,
    pub moving_pistons: Vec<([i32; 3], DiskMovingPiston)>,
    pub piston_pushes: Vec<([i32; 3], DiskMovingPiston, f32)>,
    pub block_events: Vec<([i32; 3], u16, i32, i32)>,
    pub chest_openers: Vec<([i32; 3], i32, u64)>,
    pub lid_openers: Vec<([i32; 3], i32)>,
    pub lectern_pulses: Vec<([i32; 3], i32)>,
    pub gateway_anims: Vec<([i32; 3], i64, i32)>,
    pub hoppers: Vec<([i32; 3], i32)>,
    pub chunk_block_ticks: Vec<DiskChunkTicksEntry>,
    pub chunk_fluid_ticks: Vec<DiskChunkTicksEntry>,
    pub inhabited: Vec<((i32, i32), i64)>,
    pub be_ticker_order: Vec<[i32; 3]>,
    pub be_asleep: Vec<[i32; 3]>,
    pub raid_runtime: DiskRaidRuntime,
    pub last_hurt_by_player: Vec<(u32, u128)>,
    pub love_cause: Vec<(u32, Option<u32>)>,
    pub died: Vec<u32>,
    pub persist_uuids: Vec<(u32, [i32; 4])>,
    pub mob_runtime: Vec<DiskMobRtEntry>,
    pub item_runtime: Vec<DiskItemRtEntry>,
    pub orb_runtime: Vec<(u32, u32)>,
    pub portals_entities: Vec<(u32, i32)>,
    pub tnts: Vec<DiskTntEntry>,
    pub falling: Vec<DiskFallingEntry>,
    pub boat_velocities: Vec<(u32, [f64; 3])>,
    pub cart_velocities: Vec<(u32, [f64; 3])>,
    pub projectiles: Vec<DiskProjectileEntry>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskLevelsMeta {
    pub levels: Vec<DiskLevelMeta>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskChatMessage {
    pub component_json: String,
    pub source: u8,
    pub has_indicator: bool,
    pub added_tick: u64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskMerchantOffer {
    pub base_cost_a: Option<Vec<u8>>,
    pub cost_b: Option<Vec<u8>>,
    pub result: Option<Vec<u8>>,
    pub uses: i32,
    pub max_uses: i32,
    pub reward_exp: bool,
    pub special_price_diff: i32,
    pub demand: i32,
    pub price_multiplier: f32,
    pub xp: i32,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskMerchantUi {
    pub mob: Option<u32>,
    pub mob_uuid: Option<[i32; 4]>,
    pub scroll: u32,
    pub focused: Option<u32>,
    pub level: i32,
    pub xp: i32,
    pub villager: bool,
    pub profession: String,
    pub variant: String,
    pub selection_hint: u32,
    pub active: Option<u32>,
    pub future_xp: i32,
    pub name_json: Option<String>,
    pub offers: Vec<DiskMerchantOffer>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskStationUi {
    pub kind: String,
    pub pos: [i32; 3],
    pub inputs: Vec<Option<Vec<u8>>>,
    pub result: Option<Vec<u8>>,
    pub anvil_name: String,
    pub rename_cursor: u32,
    pub rename_highlight: u32,
    pub selected: Option<u32>,
    pub start: u32,
    pub scroll: f32,
    pub beacon: [Option<u32>; 2],
    pub beacon_levels: Option<i32>,
    pub loom_selected: Option<u32>,
    pub loom_scroll: f32,
    pub loom_start_row: u32,
    pub merchant: Option<DiskMerchantUi>,
    pub enchant_costs: [i32; 3],
    pub enchant_clues: [Option<(String, u32)>; 3],
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskRecipeUi {
    pub tab: Option<String>,
    pub page: u32,
    pub search_value: String,
    pub search_cursor: u32,
    pub search_highlight: u32,
    pub search_focused: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskMountMenu {
    pub mob: u32,
    pub columns: u32,
    pub saddle: Option<Vec<u8>>,
    pub armor: Option<Vec<u8>>,
    pub items: Vec<Option<Vec<u8>>>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskSignEditor {
    pub pos: [i32; 3],
    pub front: bool,
    pub line: u32,
    pub lines: [String; 4],
    pub edit_value: String,
    pub edit_cursor: u32,
    pub edit_highlight: u32,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum DiskBookScreen {
    Edit {
        slot: u32,
        pages: Vec<String>,
        page: u32,
        signing: bool,
        title: String,
        title_value: String,
        title_cursor: u32,
        title_highlight: u32,
        page_value: String,
        page_cursor: u32,
        page_highlight: u32,
    },
    View {
        page: u32,
        lectern: Option<[i32; 3]>,
        plain_pages: Vec<String>,
    },
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskCommandBlockUi {
    pub pos: [i32; 3],
    pub cart: Option<u32>,
    pub command: String,
    pub cursor: u32,
    pub highlight: u32,
    pub display: u32,
    pub track_output: bool,
    pub mode: u8,
    pub conditional: bool,
    pub auto: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskUiSnapshot {
    pub screen: UiScreenKind,
    pub creative_tab_id: Option<String>,
    pub creative_selected: u32,
    pub creative_page: u32,
    pub creative_scroll: f32,
    pub creative_search: String,
    pub creative_search_cursor: u32,
    pub creative_search_highlight: u32,
    pub chat_input: String,
    pub chat_cursor: u32,
    pub chat_highlight: u32,
    pub chat_display: u32,
    pub chat_draft: Option<(String, bool)>,
    pub chat_draft_shown: bool,
    pub in_bed_chat: bool,
    pub has_chat_log: bool,
    pub chat_log: Vec<DiskChatMessage>,
    pub chat_sent_recent: Vec<String>,
    pub carried: Option<Vec<u8>>,
    pub craft_grid: Vec<Option<Vec<u8>>>,
    pub craft_result: Option<Vec<u8>>,
    pub craft_size: u32,
    pub craft_table: Option<[i32; 3]>,
    pub container: Option<[i32; 3]>,
    pub open_container_slots: Option<([i32; 3], u32)>,
    pub ender_open: Option<[i32; 3]>,
    pub station: Option<DiskStationUi>,
    pub recipe_ui: DiskRecipeUi,
    pub recipe_book_open: [bool; 4],
    pub recipe_book_filtering: [bool; 4],
    pub mount_menu: Option<DiskMountMenu>,
    pub sign_edit: Option<DiskSignEditor>,
    pub book: Option<DiskBookScreen>,
    pub command_block: Option<DiskCommandBlockUi>,
    pub gamemode_switcher_selected: Option<i32>,
    pub perspective: u8,
}

impl DiskUiSnapshot {
    pub fn from_live(s: &ClientUiSnapshot) -> Self {
        Self {
            screen: s.screen,
            creative_tab_id: s.creative_tab_id.clone(),
            creative_selected: s.creative_selected as u32,
            creative_page: s.creative_page,
            creative_scroll: s.creative_scroll,
            creative_search: s.creative_search.clone(),
            creative_search_cursor: s.creative_search_cursor as u32,
            creative_search_highlight: s.creative_search_highlight as u32,
            chat_input: s.chat_input.clone(),
            chat_cursor: s.chat_cursor as u32,
            chat_highlight: s.chat_highlight as u32,
            chat_display: s.chat_display as u32,
            chat_draft: s.chat_draft.clone(),
            chat_draft_shown: s.chat_draft_shown,
            in_bed_chat: s.in_bed_chat,
            has_chat_log: s.has_chat_log,
            chat_log: s
                .chat_log
                .iter()
                .map(|e| DiskChatMessage {
                    component_json: serde_json::to_string(&e.component).unwrap_or_default(),
                    source: e.source,
                    has_indicator: e.has_indicator,
                    added_tick: e.added_tick,
                })
                .collect(),
            chat_sent_recent: s.chat_sent_recent.clone(),
            carried: item_to_raw_nbt(&s.carried),
            craft_grid: items_to_raw_nbt(&s.craft_grid),
            craft_result: item_to_raw_nbt(&s.craft_result),
            craft_size: s.craft_size as u32,
            craft_table: s.craft_table,
            container: s.container,
            open_container_slots: s.open_container_slots.map(|(p, n)| (p, n as u32)),
            ender_open: s.ender_open,
            station: s.station.as_ref().map(|st| DiskStationUi {
                kind: st.kind.clone(),
                pos: st.pos,
                inputs: items_to_raw_nbt(&st.inputs),
                result: item_to_raw_nbt(&st.result),
                anvil_name: st.anvil_name.clone(),
                rename_cursor: st.rename_cursor as u32,
                rename_highlight: st.rename_highlight as u32,
                selected: st.selected.map(|v| v as u32),
                start: st.start as u32,
                scroll: st.scroll,
                beacon: [st.beacon[0].map(|v| v as u32), st.beacon[1].map(|v| v as u32)],
                beacon_levels: st.beacon_levels,
                loom_selected: st.loom_selected.map(|v| v as u32),
                loom_scroll: st.loom_scroll,
                loom_start_row: st.loom_start_row as u32,
                merchant: st.merchant.as_ref().map(|m| DiskMerchantUi {
                    mob: m.mob,
                    mob_uuid: m.mob_uuid,
                    scroll: m.scroll as u32,
                    focused: m.focused.map(|v| v as u32),
                    level: m.level,
                    xp: m.xp,
                    villager: m.villager,
                    profession: m.profession.clone(),
                    variant: m.variant.clone(),
                    selection_hint: m.selection_hint as u32,
                    active: m.active.map(|v| v as u32),
                    future_xp: m.future_xp,
                    name_json: m.name_json.clone(),
                    offers: m
                        .offers
                        .iter()
                        .map(|o| DiskMerchantOffer {
                            base_cost_a: item_to_raw_nbt(&Some(o.base_cost_a.clone())),
                            cost_b: item_to_raw_nbt(&o.cost_b),
                            result: item_to_raw_nbt(&Some(o.result.clone())),
                            uses: o.uses,
                            max_uses: o.max_uses,
                            reward_exp: o.reward_exp,
                            special_price_diff: o.special_price_diff,
                            demand: o.demand,
                            price_multiplier: o.price_multiplier,
                            xp: o.xp,
                        })
                        .collect(),
                }),
                enchant_costs: st.enchant_costs,
                enchant_clues: st.enchant_clues.clone(),
            }),
            recipe_ui: DiskRecipeUi {
                tab: s.recipe_ui.tab.clone(),
                page: s.recipe_ui.page as u32,
                search_value: s.recipe_ui.search_value.clone(),
                search_cursor: s.recipe_ui.search_cursor as u32,
                search_highlight: s.recipe_ui.search_highlight as u32,
                search_focused: s.recipe_ui.search_focused,
            },
            recipe_book_open: s.recipe_book_open,
            recipe_book_filtering: s.recipe_book_filtering,
            mount_menu: s.mount_menu.as_ref().map(|m| DiskMountMenu {
                mob: m.mob,
                columns: m.columns as u32,
                saddle: item_to_raw_nbt(&m.saddle),
                armor: item_to_raw_nbt(&m.armor),
                items: items_to_raw_nbt(&m.items),
            }),
            sign_edit: s.sign_edit.as_ref().map(|se| DiskSignEditor {
                pos: se.pos,
                front: se.front,
                line: se.line as u32,
                lines: se.lines.clone(),
                edit_value: se.edit_value.clone(),
                edit_cursor: se.edit_cursor as u32,
                edit_highlight: se.edit_highlight as u32,
            }),
            book: s.book.as_ref().map(|b| match b {
                BookScreenSnapshot::Edit {
                    slot,
                    pages,
                    page,
                    signing,
                    title,
                    title_value,
                    title_cursor,
                    title_highlight,
                    page_value,
                    page_cursor,
                    page_highlight,
                } => DiskBookScreen::Edit {
                    slot: *slot as u32,
                    pages: pages.clone(),
                    page: *page as u32,
                    signing: *signing,
                    title: title.clone(),
                    title_value: title_value.clone(),
                    title_cursor: *title_cursor as u32,
                    title_highlight: *title_highlight as u32,
                    page_value: page_value.clone(),
                    page_cursor: *page_cursor as u32,
                    page_highlight: *page_highlight as u32,
                },
                BookScreenSnapshot::View {
                    page,
                    lectern,
                    plain_pages,
                } => DiskBookScreen::View {
                    page: *page as u32,
                    lectern: *lectern,
                    plain_pages: plain_pages.clone(),
                },
            }),
            command_block: s.command_block.as_ref().map(|c| DiskCommandBlockUi {
                pos: c.pos,
                cart: c.cart,
                command: c.command.clone(),
                cursor: c.cursor as u32,
                highlight: c.highlight as u32,
                display: c.display as u32,
                track_output: c.track_output,
                mode: c.mode,
                conditional: c.conditional,
                auto: c.auto,
            }),
            gamemode_switcher_selected: s.gamemode_switcher_selected,
            perspective: s.perspective,
        }
    }

    pub fn to_live(self) -> ClientUiSnapshot {
        ClientUiSnapshot {
            screen: self.screen,
            creative_tab_id: self.creative_tab_id,
            creative_selected: self.creative_selected as usize,
            creative_page: self.creative_page,
            creative_scroll: self.creative_scroll,
            creative_search: self.creative_search,
            creative_search_cursor: self.creative_search_cursor as usize,
            creative_search_highlight: self.creative_search_highlight as usize,
            chat_input: self.chat_input,
            chat_cursor: self.chat_cursor as usize,
            chat_highlight: self.chat_highlight as usize,
            chat_display: self.chat_display as usize,
            chat_draft: self.chat_draft,
            chat_draft_shown: self.chat_draft_shown,
            in_bed_chat: self.in_bed_chat,
            has_chat_log: self.has_chat_log,
            chat_log: self
                .chat_log
                .into_iter()
                .filter_map(|e| {
                    let comp = serde_json::from_str(&e.component_json).ok()?;
                    Some(ChatMessageSnapshot {
                        component: comp,
                        source: e.source,
                        has_indicator: e.has_indicator,
                        added_tick: e.added_tick,
                    })
                })
                .collect(),
            chat_sent_recent: self.chat_sent_recent,
            carried: item_from_raw_nbt(&self.carried),
            craft_grid: items_from_raw_nbt(&self.craft_grid),
            craft_result: item_from_raw_nbt(&self.craft_result),
            craft_size: self.craft_size as usize,
            craft_table: self.craft_table,
            container: self.container,
            open_container_slots: self.open_container_slots.map(|(p, n)| (p, n as usize)),
            ender_open: self.ender_open,
            station: self.station.map(|st| StationUiSnapshot {
                kind: st.kind,
                pos: st.pos,
                inputs: items_from_raw_nbt(&st.inputs),
                result: item_from_raw_nbt(&st.result),
                anvil_name: st.anvil_name,
                rename_cursor: st.rename_cursor as usize,
                rename_highlight: st.rename_highlight as usize,
                selected: st.selected.map(|v| v as usize),
                start: st.start as usize,
                scroll: st.scroll,
                beacon: [
                    st.beacon[0].map(|v| v as usize),
                    st.beacon[1].map(|v| v as usize),
                ],
                beacon_levels: st.beacon_levels,
                loom_selected: st.loom_selected.map(|v| v as usize),
                loom_scroll: st.loom_scroll,
                loom_start_row: st.loom_start_row as usize,
                merchant: st.merchant.map(|m| MerchantUiSnapshot {
                    mob: m.mob,
                    mob_uuid: m.mob_uuid,
                    scroll: m.scroll as usize,
                    focused: m.focused.map(|v| v as usize),
                    level: m.level,
                    xp: m.xp,
                    villager: m.villager,
                    profession: m.profession,
                    variant: m.variant,
                    selection_hint: m.selection_hint as usize,
                    active: m.active.map(|v| v as usize),
                    future_xp: m.future_xp,
                    name_json: m.name_json,
                    offers: m
                        .offers
                        .into_iter()
                        .filter_map(|o| {
                            Some(MerchantOfferSnapshot {
                                base_cost_a: item_from_raw_nbt(&o.base_cost_a)?,
                                cost_b: item_from_raw_nbt(&o.cost_b),
                                result: item_from_raw_nbt(&o.result)?,
                                uses: o.uses,
                                max_uses: o.max_uses,
                                reward_exp: o.reward_exp,
                                special_price_diff: o.special_price_diff,
                                demand: o.demand,
                                price_multiplier: o.price_multiplier,
                                xp: o.xp,
                            })
                        })
                        .collect(),
                }),
                enchant_costs: st.enchant_costs,
                enchant_clues: st.enchant_clues,
            }),
            recipe_ui: RecipeUiSnapshot {
                tab: self.recipe_ui.tab,
                page: self.recipe_ui.page as usize,
                search_value: self.recipe_ui.search_value,
                search_cursor: self.recipe_ui.search_cursor as usize,
                search_highlight: self.recipe_ui.search_highlight as usize,
                search_focused: self.recipe_ui.search_focused,
            },
            recipe_book_open: self.recipe_book_open,
            recipe_book_filtering: self.recipe_book_filtering,
            mount_menu: self.mount_menu.map(|m| MountMenuSnapshot {
                mob: m.mob,
                columns: m.columns as usize,
                saddle: item_from_raw_nbt(&m.saddle),
                armor: item_from_raw_nbt(&m.armor),
                items: items_from_raw_nbt(&m.items),
            }),
            sign_edit: self.sign_edit.map(|se| SignEditorSnapshot {
                pos: se.pos,
                front: se.front,
                line: se.line as usize,
                lines: se.lines,
                edit_value: se.edit_value,
                edit_cursor: se.edit_cursor as usize,
                edit_highlight: se.edit_highlight as usize,
            }),
            book: self.book.map(|b| match b {
                DiskBookScreen::Edit {
                    slot,
                    pages,
                    page,
                    signing,
                    title,
                    title_value,
                    title_cursor,
                    title_highlight,
                    page_value,
                    page_cursor,
                    page_highlight,
                } => BookScreenSnapshot::Edit {
                    slot: slot as usize,
                    pages,
                    page: page as usize,
                    signing,
                    title,
                    title_value,
                    title_cursor: title_cursor as usize,
                    title_highlight: title_highlight as usize,
                    page_value,
                    page_cursor: page_cursor as usize,
                    page_highlight: page_highlight as usize,
                },
                DiskBookScreen::View {
                    page,
                    lectern,
                    plain_pages,
                } => BookScreenSnapshot::View {
                    page: page as usize,
                    lectern,
                    plain_pages,
                },
            }),
            command_block: self.command_block.map(|c| CommandBlockUiSnapshot {
                pos: c.pos,
                cart: c.cart,
                command: c.command,
                cursor: c.cursor as usize,
                highlight: c.highlight as usize,
                display: c.display as usize,
                track_output: c.track_output,
                mode: c.mode,
                conditional: c.conditional,
                auto: c.auto,
            }),
            gamemode_switcher_selected: self.gamemode_switcher_selected,
            perspective: self.perspective.min(2),
        }
    }
}