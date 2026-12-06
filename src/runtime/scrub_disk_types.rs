use super::super::Dim;
use super::disk_schema::*;
use super::potions_ext::{DiskPotionVictim, DiskThrownPotion};
use super::rrbin::{rrbin_bytes, rrbin_opt_bytes, rrbin_vec_opt_bytes};
use super::snapshots::*;
use std::collections::{BTreeMap, HashMap};

pub const SCRUB_DISK_INDEX_MAGIC: [u8; 4] = *b"RRSI";
pub const SCRUB_DISK_CLIENT_MAGIC: [u8; 4] = *b"RRCG";
pub const SCRUB_DISK_SERVER_MAGIC: [u8; 4] = *b"RRSG";
pub const SCRUB_DISK_POOL_MAGIC: [u8; 4] = *b"RRSP";
pub const SCRUB_DISK_UNLOADED_MAGIC: [u8; 4] = *b"RRSU";
pub const SCRUB_DISK_FORMAT_VER: u16 = 3;
pub const SCRUB_DISK_CODEC_NONE: u8 = 0;
pub const SCRUB_DISK_CODEC_LZ4: u8 = 1;
pub const SCRUB_DISK_CODEC_ZLIB: u8 = 2;
pub const SCRUB_DISK_MAX_BLOB: usize = 512 * 1024 * 1024;
pub const DEFAULT_SCRUB_DISK_LIMIT_MB: i32 = 4096;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskOptBytes(#[serde(with = "rrbin_opt_bytes")] pub Option<Vec<u8>>);

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskOptItemVec(#[serde(with = "rrbin_vec_opt_bytes")] pub Vec<Option<Vec<u8>>>);

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskClientSegMeta {
    pub seg_id: u64,
    pub min_tick: i64,
    pub max_tick: i64,
    pub frame_count: u32,
    pub compressed_bytes: u64,
    pub raw_bytes: u64,
    pub block_zlib_len: u32,
    pub block_raw_len: u32,
    pub full_zlib_len: u32,
    pub full_raw_len: u32,
    pub has_world_deltas: bool,
    pub has_sounds: bool,
    pub crc32: u32,
    pub filename: String,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskServerSegMeta {
    pub seg_id: u64,
    pub branch_id: u32,
    pub parent_seg_id: u64,
    pub is_keyframe: bool,
    pub min_tick: i64,
    pub max_tick: i64,
    pub tick_count: u32,
    pub compressed_bytes: u64,
    pub raw_bytes: u64,
    pub crc32: u32,
    pub filename: String,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskScrubIndex {
    pub version: u16,
    pub world_seed: i64,
    pub next_client_seg_id: u64,
    pub next_server_seg_id: u64,
    pub client_segs: Vec<DiskClientSegMeta>,
    pub server_segs: Vec<DiskServerSegMeta>,
    pub meta_bytes: u64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum DiskLightData {
    Uniform(u8),
    Sky(#[serde(with = "rrbin_bytes")] Vec<u8>, u8),
    Block(#[serde(with = "rrbin_bytes")] Vec<u8>, u8),
    Full(#[serde(with = "rrbin_bytes")] Vec<u8>),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum DiskBlocksData {
    Uniform(u32),
    Paletted {
        palette: Vec<u32>,
        #[serde(with = "rrbin_bytes")]
        data: Vec<u8>,
    },
    Array(Vec<u32>),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum DiskBiomesData {
    Uniform(u32),
    Paletted {
        palette: Vec<u32>,
        #[serde(with = "rrbin_bytes")]
        data: Vec<u8>,
    },
    Array(Vec<u32>),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskSectionData {
    pub blocks: DiskBlocksData,
    pub biomes: DiskBiomesData,
    pub light: DiskLightData,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskPooledChunk {
    pub x: i32,
    pub z: i32,
    pub min_y: i32,
    pub section_ids: Vec<u32>,
    pub lit: bool,
    pub light_loaded: bool,
    pub fresh: bool,
    pub generated: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskChunkData {
    pub x: i32,
    pub z: i32,
    pub min_y: i32,
    pub sections: Vec<DiskSectionData>,
    pub lit: bool,
    pub light_loaded: bool,
    pub fresh: bool,
    pub generated: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskBlockDelta {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub old_state: u32,
    pub new_state: u32,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskSectionDelta {
    pub cx: i32,
    pub cz: i32,
    pub s_idx: usize,
    pub old_section: DiskSectionData,
    pub new_section: DiskSectionData,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskClientTickBlocks {
    pub game_time: i64,
    pub dim: String,
    pub block_deltas: Vec<DiskBlockDelta>,
    pub section_swaps: Vec<DiskSectionDelta>,
    pub biome_deltas: Vec<DiskSectionDelta>,
    pub light_deltas: Vec<DiskSectionDelta>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskClientSegBlocks {
    pub min_tick: i64,
    pub max_tick: i64,
    pub ticks: Vec<DiskClientTickBlocks>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskWeather {
    pub clear_time: i32,
    pub rain_time: i32,
    pub thunder_time: i32,
    pub raining: bool,
    pub thundering: bool,
    pub rain_level: [f32; 2],
    pub thunder_level: [f32; 2],
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskBossBarEntry {
    pub title_text: String,
    pub progress: f32,
    pub color: usize,
    pub overlay: usize,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskBossOverlay {
    pub bars: Vec<DiskBossBarEntry>,
    pub darken: bool,
    pub music: bool,
    pub fog: bool,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskBeAnims {
    pub chests: Vec<([i32; 3], bool, f32, f32)>,
    pub shulkers: Vec<([i32; 3], i32, u8, f32, f32)>,
    pub books: Vec<([i32; 3], i32, f32, f32, f32, f32, f32, f32, f32, f32, f32)>,
    pub bells: Vec<([i32; 3], i32, bool, Option<u8>, i64, bool, i32)>,
    pub conduits: Vec<([i32; 3], i32, f32, bool, bool, Vec<[i32; 3]>)>,
    pub skulls: Vec<([i32; 3], bool, i32)>,
    pub pots: Vec<([i32; 3], i64, Option<u8>)>,
    pub gateways: Vec<([i32; 3], i64, i32)>,
    pub gateway_servers: Vec<([i32; 3], i64, i32)>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskMovingPistonAnim {
    pub pos: [i32; 3],
    pub moved_state: u32,
    pub direction: u8,
    pub extending: bool,
    pub source: bool,
    pub progress: f32,
    pub previous_progress: f32,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskSoundRec {
    pub identifier: String,
    pub sound_key: Option<String>,
    pub position: [f64; 3],
    pub relative: bool,
    pub volume: f32,
    pub pitch: f32,
    pub attenuation_distance: i32,
    pub looping: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskMobPose {
    pub id: u32,
    pub template_idx: u32,
    pub pos: [f64; 3],
    pub yaw: f32,
    pub body_yaw: f32,
    pub head_yaw: f32,
    pub head_pitch: f32,
    pub limb_position: f32,
    pub limb_speed: f32,
    pub attack_anim: f32,
    pub swell: f32,
    pub health: f32,
    pub alive: bool,
    pub hurt_time: i32,
    pub death_time: i32,
    pub sheared: bool,
    pub color: u8,
    pub size: i32,
    pub profession: u8,
    pub villager_level: i32,
    pub variant: u8,
    pub variant2: u8,
    pub variant3: u8,
    pub age: i32,
    pub sitting: bool,
    pub sitting_pose: bool,
    pub charged: bool,
    pub invisible: bool,
    pub glowing: bool,
    pub fire_ticks: i32,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskParticleTick {
    pub id: u32,
    pub template_id: u32,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub size: f32,
    pub rgba: [f32; 4],
    pub age: i32,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskEntityPose {
    pub id: u32,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub extra_i32: i32,
    pub extra_u16: u16,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskBoltEntry {
    pub id: u32,
    pub at: [f64; 3],
    pub life: i32,
    pub flashes: i32,
    pub seed: i64,
    pub visual_only: bool,
    pub cause: Option<Option<u32>>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum DiskTakenVisual {
    Item(#[serde(with = "rrbin_bytes")] Vec<u8>, DiskItemRtEntry),
    Orb(#[serde(with = "rrbin_bytes")] Vec<u8>, u32),
    Arrow(String, #[serde(with = "rrbin_bytes")] Vec<u8>, DiskProjectileEntry),
    Trident {
        id: u32,
        #[serde(with = "rrbin_bytes")]
        nbt: Vec<u8>,
        position: [f64; 3],
        yaw: f32,
        pitch: f32,
    },
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskPickupEntry {
    pub entity_id: u32,
    pub taken: DiskTakenVisual,
    pub collector_mob: Option<u32>,
    pub life: u32,
    pub target: [f64; 3],
    pub target_old: [f64; 3],
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskVisualFx {
    pub eye_height: f32,
    pub eye_height_old: f32,
    pub vignette_brightness: f32,
    pub portal: f32,
    pub o_portal: f32,
    pub nausea: f32,
    pub o_nausea: f32,
    pub spinning_time: f32,
    pub spinning_speed: f32,
    #[serde(with = "rrbin_opt_bytes")]
    pub activation_item: Option<Vec<u8>>,
    pub title_text: Option<String>,
    pub subtitle_text: Option<String>,
    pub title_time: i32,
    pub fade_in: i32,
    pub stay: i32,
    pub fade_out: i32,
    pub overlay_text: Option<String>,
    pub overlay_time: i32,
    pub overlay_animated: bool,
    pub effects_tick_count: i32,
    pub effects_changes: u32,
    pub effects: Vec<DiskSavedEffect>,
    pub bolts: Vec<DiskBoltEntry>,
    pub pickups: Vec<DiskPickupEntry>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskCrystalEntry {
    pub id: u32,
    pub pos: [f64; 3],
    pub show_bottom: bool,
    pub time: i32,
    pub beam: Option<[i32; 3]>,
    pub invulnerable: bool,
    pub fall: (bool, f64),
    pub motion: [f64; 3],
    pub rot: [f32; 2],
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskFangsEntry {
    pub id: u32,
    pub pos: [f64; 3],
    pub yaw: f32,
    pub warmup: i32,
    pub life: i32,
    pub owner: u32,
    pub started: bool,
    pub velocity: Option<[f64; 3]>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskDimVisualEntry {
    pub dim: String,
    pub shape_sky_light: bool,
    pub shape_has_ceiling: bool,
    pub shape_min_y: i32,
    pub shape_height: i32,
    pub shape_logical_height: i32,
    pub sky_light: bool,
    pub nether_shading: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskClientFrame {
    pub game_time: i64,
    pub dim: String,
    pub day_time: i64,
    pub weather: DiskWeather,
    #[serde(with = "rrbin_opt_bytes")]
    pub border_nbt: Option<Vec<u8>>,
    pub boss_overlay: Option<DiskBossOverlay>,
    pub sculk_darkness: (f32, f32),
    pub flash: u32,
    pub be_anims: Option<DiskBeAnims>,
    pub spawner_spins: Vec<([i32; 3], f64, f64, i32)>,
    pub moving_pistons: Vec<DiskMovingPistonAnim>,
    pub player_pos: [f64; 3],
    pub player_yaw: f32,
    pub player_pitch: f32,
    pub player_selected: usize,
    pub player_inventory: Option<DiskOptItemVec>,
    pub player_armor: Option<DiskOptItemVec>,
    pub player_offhand: Option<DiskOptBytes>,
    pub player_using: Option<(usize, u32)>,
    pub player_use_duration: i32,
    pub player_health: f32,
    pub player_absorption: f32,
    pub player_food: i32,
    pub player_fire_ticks: i32,
    pub player_air: i32,
    pub player_ticks_frozen: i32,
    pub player_sneaking: bool,
    pub player_fall_flying: bool,
    pub player_game_mode: i32,
    pub player_previous_game_mode: Option<i32>,
    pub player_xp: (i32, f32, i32, i32),
    pub player_acting_abilities: Option<(bool, bool, bool, bool, bool, f32, f32)>,
    pub player_abilities: (bool, bool, bool, bool, f32),
    pub mobs: Vec<DiskMobPose>,
    pub items: Vec<DiskEntityPose>,
    pub orbs: Vec<DiskEntityPose>,
    pub tnts: Vec<DiskEntityPose>,
    pub falling: Vec<DiskEntityPose>,
    pub boats: Vec<DiskEntityPose>,
    pub carts: Vec<DiskEntityPose>,
    pub projectiles: Vec<DiskEntityPose>,
    pub tridents: Vec<DiskEntityPose>,
    pub rockets: Vec<DiskEntityPose>,
    pub crystals: Vec<DiskEntityPose>,
    pub paintings_nbt: Option<Vec<(u32, Vec<u8>, [i32; 3], u8, String, i32, i32, u32)>>,
    pub item_frames_nbt: Option<Vec<(u32, [i32; 3], u8, bool, Option<Vec<u8>>, i8, f32)>>,
    pub armor_stands_nbt: Option<Vec<(u32, Vec<u8>, [f64; 3], f32, f32)>>,
    pub cushions_nbt: Option<Vec<(u32, [f64; 3], [i32; 3], f32, u8)>>,
    pub others: Option<Vec<DiskOtherEntityEntry>>,
    pub dragon: Option<(u32, Vec<u8>)>,
    pub breath_clouds: Option<Vec<DiskBreathEntry>>,
    pub fangs: Option<Vec<DiskFangsEntry>>,
    pub thrown_potions: Vec<(u32, [f64; 3], [f64; 3], u32)>,
    pub hook: Option<(u32, [f64; 3], [f64; 3], i32, bool)>,
    pub break_progress: Vec<(i32, [i32; 3], u8)>,
    pub arm_swing: (bool, u8, f32, f32, i32, i32, f32, f32),
    pub particles: Vec<DiskParticleTick>,
    pub elder_guardians: Vec<i32>,
    pub sounds: Vec<DiskSoundRec>,
    pub fov_modifier: f32,
    pub avatar_walk_dist: f32,
    pub avatar_bob: f32,
    pub player_sprinting: bool,
    pub player_hurt_time: i32,
    pub player_hurt_dir: f32,
    pub carried: Option<DiskOptBytes>,
    pub inv_drag: Option<(i32, Vec<usize>)>,
    pub craft_grid: Option<DiskOptItemVec>,
    pub ender_items: Option<DiskOptItemVec>,
    pub visible_hands: Option<Vec<(usize, Option<Vec<u8>>)>>,
    pub hands_replaced: [bool; 2],
    pub cursor_pos: [f32; 2],
    pub pointer_captured: bool,
    pub ui: Option<DiskUiSnapshot>,
    pub open_container_bes: Option<Option<Vec<([i32; 3], String, Vec<u8>)>>>,
    pub visual_fx: Option<DiskVisualFx>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskOtherEntityEntry {
    pub id: u32,
    pub kind: String,
    pub pos: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    #[serde(with = "rrbin_opt_bytes")]
    pub raw_nbt: Option<Vec<u8>>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskBreathEntry {
    pub id: u32,
    #[serde(with = "rrbin_bytes")]
    pub nbt: Vec<u8>,
    pub at: [f64; 3],
    pub motion: [f64; 3],
    pub radius: f32,
    pub age: i32,
    pub duration: i32,
    pub from_dragon: bool,
    pub potion_none: bool,
    pub victims: Vec<DiskPotionVictim>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskHandContinuity {
    pub swing_current: Option<(u8, u8, i32, i32)>,
    pub swing_ticks: i32,
    pub swing_old_anim: f32,
    pub swing_anim: f32,
    pub swings_started: u32,
    pub heights: [f32; 4],
    pub sway: [f32; 4],
    pub hand_strength_ticker: i32,
    pub hand_strength_swap: i32,
    pub visible_hands: Vec<(usize, Option<Vec<u8>>)>,
    pub hands_replaced: [bool; 2],
    pub clicks_miss_time: i32,
    pub clicks_right_delay: i32,
    pub clicks_destroying: (i32, bool, [i32; 3], u8),
    pub attack_ticks: u32,
    pub attack_item: Option<String>,
    pub hotbar_pop: [u8; 10],
    pub mining: Option<([i32; 3], f32, f32, u32)>,
    pub destroy_delay: u32,
    pub destroying: Vec<(i32, [i32; 3], u8, i64)>,
    pub using: Option<(usize, u32)>,
    pub use_duration: i32,
    pub use_delay: u32,
    pub use_start_ticks_set: bool,
    #[serde(with = "rrbin_opt_bytes")]
    pub use_start_item: Option<Vec<u8>>,
    pub avatar: ([f32; 4], [f64; 3], [f64; 3]),
    pub player_ground: Option<(bool, bool, bool, Option<[i32; 3]>)>,
    pub player_velocity: Option<[f64; 3]>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskClientContinuityTick {
    pub game_time: i64,
    pub dim: String,
    pub hand: Option<DiskHandContinuity>,
    pub remote_mining: Option<(Option<([i32; 3], u8, f32)>, Option<Vec<u8>>, bool, u32)>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskClientSegFull {
    pub frames: Vec<DiskClientFrame>,
    pub continuity: Vec<DiskClientContinuityTick>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskMobProfile {
    pub name: Option<String>,
    pub uuid: Option<u128>,
    pub properties: Vec<(String, String, Option<String>)>,
    pub body: Option<String>,
    pub cape: Option<String>,
    pub elytra: Option<String>,
    pub slim: Option<bool>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskMobFull {
    pub id: u32,
    pub kind_id: String,
    #[serde(with = "rrbin_bytes")]
    pub nbt: Vec<u8>,
    pub rt: DiskMobRtEntry,
    pub yaw: f32,
    pub prev_yaw: f32,
    pub body_yaw: f32,
    pub prev_body_yaw: f32,
    pub head_yaw: f32,
    pub prev_head_yaw: f32,
    pub head_pitch: f32,
    pub prev_head_pitch: f32,
    pub health: f32,
    pub hurt_time: i32,
    pub death_time: i32,
    pub removed: bool,
    pub skin: Option<String>,
    pub slim: bool,
    pub cape: Option<String>,
    pub profile: Option<DiskMobProfile>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskParticleTemplate {
    pub ty_name: String,
    pub pos: [f64; 3],
    pub prev: [f64; 3],
    pub vel: [f64; 3],
    pub on_ground: bool,
    pub age: i32,
    pub lifetime: i32,
    pub gravity: f32,
    pub size: f32,
    pub rgba: [f32; 4],
    pub uv: [f32; 4],
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskClientPools {
    pub section_pool: Vec<DiskSectionData>,
    pub mob_templates: Vec<Option<DiskMobFull>>,
    pub mob_template_ticks: Vec<(i64, i64)>,
    pub particle_templates: Vec<Option<DiskParticleTemplate>>,
    pub unloaded_chunks: Vec<(String, i32, i32, i64, DiskPooledChunk)>,
    pub dim_snapshots: Vec<(String, i64, Vec<DiskPooledChunk>)>,
    pub dim_visuals: Vec<DiskDimVisualEntry>,
    pub checkpoint_markers: Vec<i64>,
    pub dim_markers: Vec<(i64, String)>,
    pub damage_markers: Vec<i64>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskGuestPlayCont {
    pub mining: Option<([i32; 3], f32, f32, u32)>,
    pub destroy_delay: u32,
    pub digging: Option<([i32; 3], [i32; 3])>,
    pub dig_elapsed: u64,
    pub has_dig_clock: bool,
    pub destroy_pos: Option<[i32; 3]>,
    pub delayed: Option<([i32; 3], u64)>,
    pub last_progress: i32,
    pub attack_ticks: u32,
    pub attack_item: Option<String>,
    pub swing_current: Option<(u8, u8, i32, i32)>,
    pub swing_ticks: i32,
    pub swing_old_anim: f32,
    pub swing_anim: f32,
    pub using: Option<(usize, u32)>,
    pub use_duration: i32,
    pub use_delay: u32,
    pub use_ticks_set: bool,
    pub use_start_item: Option<Vec<u8>>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskBoatServer {
    pub id: u32,
    pub wood: String,
    pub pos: [f64; 3],
    pub previous: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub previous_yaw: f32,
    pub pitch: f32,
    pub delta_rotation: f32,
    pub status: u8,
    pub old_status: u8,
    pub status_known: bool,
    pub water_level: f64,
    pub land_friction: f32,
    pub out_of_control: f32,
    pub bubble_time: i32,
    pub above_bubble_column: bool,
    pub bubble_down: bool,
    pub eject_riders: bool,
    pub tick_count: i32,
    pub bubble_multiplier: f32,
    pub bubble_angle: f32,
    pub bubble_angle_old: f32,
    pub hurt_time: i32,
    pub hurt_dir: i32,
    pub damage: f32,
    pub fire_ticks: i32,
    pub ticks_frozen: i32,
    pub no_gravity: bool,
    pub paddles: [f32; 2],
    pub paddling: [bool; 2],
    pub paddle_controller: bool,
    pub input: [bool; 4],
    pub on_ground: bool,
    pub fall_distance: f64,
    pub stuck: [f64; 3],
    pub chest: bool,
    #[serde(with = "rrbin_vec_opt_bytes")]
    pub items: Vec<Option<Vec<u8>>>,
    pub age: i32,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskCartServer {
    pub id: u32,
    pub kind: String,
    #[serde(with = "rrbin_bytes")]
    pub nbt: Vec<u8>,
    pub pos: [f64; 3],
    pub previous: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub no_gravity: bool,
    pub fall_distance: f64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskTntServer {
    pub id: u32,
    pub rot: [f32; 2],
    pub pos: [f64; 3],
    pub previous: [f64; 3],
    pub vel: [f64; 3],
    pub fuse: i32,
    pub on_ground: bool,
    pub fall_distance: f64,
    pub stuck: [f64; 3],
    pub in_water: bool,
    pub no_gravity: bool,
    pub power: f32,
    pub used_portal: bool,
    pub block_state: Option<u32>,
    pub owner: Option<(bool, u32)>,
    pub guest: Option<u32>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskFallingServer {
    pub id: u32,
    pub rot: [f32; 2],
    pub state: u32,
    pub start_pos: [i32; 3],
    pub pos: [f64; 3],
    pub previous: [f64; 3],
    pub vel: [f64; 3],
    pub age: i32,
    pub no_gravity: bool,
    pub drop_item: bool,
    pub fall_distance: f64,
    pub stuck: [f64; 3],
    pub hurt_entities: bool,
    pub cancel_drop: bool,
    pub damage_per_dist: f32,
    pub damage_max: i32,
    pub on_ground: bool,
    pub portal: (i32, Option<([i32; 3], i32, bool)>),
    pub saved: Option<([i32; 4], Vec<u8>)>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskProjectileServer {
    pub id: u32,
    pub kind_tag: u8,
    pub kind_id: String,
    #[serde(with = "rrbin_bytes")]
    pub nbt: Vec<u8>,
    pub pos: [f64; 3],
    pub previous: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub previous_yaw: f32,
    pub previous_pitch: f32,
    pub age: u32,
    pub stuck: bool,
    pub stuck_speed: [f64; 3],
    pub left_owner: bool,
    pub has_been_shot: bool,
    pub acceleration: f64,
    pub owner: Option<(bool, u32)>,
    pub owner_vehicle: Option<u32>,
    pub owner_uuid: Option<[i32; 4]>,
    pub guest: Option<u32>,
    pub bonus_damage: f32,
    pub bonus_punch: u32,
    pub bonus_pierce: u32,
    pub no_deflect_ticks: u8,
    pub in_block_state_id: Option<u32>,
    pub bullet_target: Option<(bool, u32)>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskCowGuest {
    pub meta: DiskGuestMeta,
    pub dimension: String,
    pub velocity: [f64; 3],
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
    #[serde(with = "rrbin_vec_opt_bytes")]
    pub craft_grid: Vec<Option<Vec<u8>>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub craft_result: Option<Vec<u8>>,
    pub effects_tick_count: i32,
    pub effects_changes: u32,
    #[serde(with = "rrbin_vec_opt_bytes")]
    pub inventory: Vec<Option<Vec<u8>>>,
    #[serde(with = "rrbin_vec_opt_bytes")]
    pub armor: Vec<Option<Vec<u8>>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub offhand: Option<Vec<u8>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub carried: Option<Vec<u8>>,
    #[serde(with = "rrbin_vec_opt_bytes")]
    pub ender_items: Vec<Option<Vec<u8>>>,
    pub selected: usize,
    #[serde(with = "rrbin_bytes")]
    pub attachments_nbt: Vec<u8>,
    #[serde(with = "rrbin_opt_bytes")]
    pub saved_nbt: Option<Vec<u8>>,
    pub stats: BTreeMap<String, BTreeMap<String, i32>>,
    pub recipe_book: (bool, bool, bool, bool, bool, bool, bool, bool, Vec<String>, Vec<String>),
    pub play_continuity: Option<DiskGuestPlayCont>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskCowLevel {
    pub chunk_changes: Vec<((i32, i32), Option<DiskPooledChunk>)>,
    pub be_changes: Vec<([i32; 3], Option<(String, Vec<u8>)>)>,
    pub be_ticker_order: Option<Vec<[i32; 3]>>,
    pub be_asleep: Option<Vec<[i32; 3]>>,
    pub block_names: Option<Vec<([i32; 3], Vec<u8>)>>,
    pub be_attachments: Option<Vec<([i32; 3], Vec<u8>)>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub world_attachments_nbt: Option<Vec<u8>>,
    pub chest_openers: Option<Vec<([i32; 3], i32, u64)>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub border_nbt: Option<Vec<u8>>,
    pub shulker_anims: Vec<([i32; 3], i32, u8, f32, f32)>,
    pub gateway_anims: Vec<([i32; 3], i64, i32)>,
    pub fangs: Option<Vec<DiskFangsEntry>>,
    pub ominous_spawners: Option<Vec<(u32, Vec<u8>)>>,
    pub portals_entities: Option<Vec<(u32, i32, Option<([i32; 3], i32, bool)>)>>,
    pub lectern_pulses: Option<Vec<([i32; 3], i32)>>,
    pub lid_openers: Option<Vec<([i32; 3], i32)>>,
    pub inhabited_changes: Vec<((i32, i32), Option<i64>)>,
    pub end_clock: i64,
    pub random_state: u64,
    pub random_gauss: Option<u64>,
    pub forced_chunks: Option<Vec<(i32, i32)>>,
    pub chunk_tick_changes: Vec<((i32, i32), Option<(Vec<DiskChunkTicksEntry>, Vec<DiskChunkTicksEntry>)>)>,
    pub random_tick_value: i32,
    pub comparator_outputs: Option<Vec<([i32; 3], i32)>>,
    pub torch_toggles: Option<Vec<([i32; 3], i64)>>,
    pub moving_pistons: Option<Vec<([i32; 3], DiskMovingPiston)>>,
    pub piston_pushes: Option<Vec<([i32; 3], DiskMovingPiston, f32)>>,
    pub block_events: Option<Vec<([i32; 3], u16, i32, i32)>>,
    pub hoppers: Option<Vec<([i32; 3], i32)>>,
    pub mob_changes: Vec<(u32, Option<DiskMobFull>)>,
    pub mob_order_changed: Option<Vec<u32>>,
    pub dropped_nbt: Option<Vec<(u32, Vec<u8>, DiskItemRtEntry)>>,
    pub orbs_nbt: Option<Vec<(u32, Vec<u8>, u32)>>,
    pub projectiles_nbt: Option<Vec<DiskProjectileServer>>,
    pub boats_nbt: Option<Vec<DiskBoatServer>>,
    pub carts_nbt: Option<Vec<DiskCartServer>>,
    pub tnts_nbt: Option<Vec<DiskTntServer>>,
    pub falling_nbt: Option<Vec<DiskFallingServer>>,
    pub paintings_nbt: Option<Vec<(u32, Vec<u8>, [i32; 3], u8, String, i32, i32, u32)>>,
    pub item_frames_nbt: Option<Vec<(u32, [i32; 3], u8, bool, Option<Vec<u8>>, i8, f32)>>,
    pub armor_stands_nbt: Option<Vec<(u32, Vec<u8>, [f64; 3], f32, f32)>>,
    pub cushions_nbt: Option<Vec<(u32, [f64; 3], [i32; 3], f32, u8)>>,
    pub others: Option<Vec<DiskOtherEntityEntry>>,
    pub dragon: Option<(u32, Vec<u8>)>,
    pub tridents: Option<Vec<(u32, Vec<u8>, [f64; 3], i32, bool, u32, Option<u32>)>>,
    pub rockets: Option<Vec<(u32, Vec<u8>, bool, Option<u32>, Option<(u8, u32)>, Option<u32>)>>,
    pub breath_clouds: Option<Vec<DiskBreathEntry>>,
    pub thrown_potions: Option<Vec<DiskThrownPotion>>,
    pub crystals: Option<Vec<DiskCrystalEntry>>,
    pub knot_ids: Option<Vec<([i32; 3], u32)>>,
    pub persist_uuid_changes: Vec<(u32, Option<[i32; 4]>)>,
    pub persist_raw_changes: Vec<(u32, Option<Vec<u8>>)>,
    pub persist_passenger_slots: Option<Vec<(u32, Vec<(bool, u32, Option<Vec<u8>>)>)>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub raids_nbt: Option<Vec<u8>>,
    pub raid_runtime: Option<DiskRaidRuntime>,
    pub last_hurt_by_player: Option<Vec<(u32, u128)>>,
    pub love_cause: Option<Vec<(u32, Option<u32>)>>,
    pub died: Option<Vec<u32>>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskServerTick {
    pub anchor_ids: Vec<u128>,
    pub policy: DiskPolicy,
    pub game_time: i64,
    pub day_time: i64,
    pub weather: DiskWeather,
    pub health_rules: DiskHealthRules,
    #[serde(with = "rrbin_opt_bytes")]
    pub rules_nbt: Option<Vec<u8>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub border_nbt: Option<Vec<u8>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub bossbars_nbt: Option<Vec<u8>>,
    #[serde(with = "rrbin_bytes")]
    pub sculk_tracker_nbt: Vec<u8>,
    pub sculk_darkness: (f32, f32),
    #[serde(with = "rrbin_opt_bytes")]
    pub fight_tag: Option<Vec<u8>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub trader_tag: Option<Vec<u8>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub rand_sequences_nbt: Option<Vec<u8>>,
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
    pub det_rng_uniquifier: i64,
    pub cat_tick: i32,
    pub phantom_tick: i32,
    pub patrol_next_tick: i32,
    pub trader_tick_delay: i32,
    pub trader_dirty: bool,
    pub village_siege: DiskVillageSiege,
    #[serde(with = "rrbin_opt_bytes")]
    pub player_extra: Option<Vec<u8>>,
    pub shoulder_time: Vec<([i32; 4], i64)>,
    pub fangs: Option<Vec<DiskFangsEntry>>,
    pub ominous_spawners: Option<Vec<(u32, Vec<u8>)>>,
    pub portals_entities: Option<Vec<(u32, i32, Option<([i32; 3], i32, bool)>)>>,
    pub end_gateway_cooldowns: Option<Vec<(u32, i32)>>,
    pub lectern_pulses: Option<Vec<([i32; 3], i32)>>,
    pub player_beds: Vec<(String, [i32; 3])>,
    pub sleep_seen: (i64, i64),
    pub lead_killers: Option<Vec<(u32, u128, String)>>,
    pub lid_openers: Option<Vec<([i32; 3], i32)>>,
    pub entity_attachments: Option<Vec<(u32, Vec<u8>)>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub player_attachments: Option<Vec<u8>>,
    pub guest_attachments: Option<Vec<(u128, Vec<u8>)>>,
    pub scheduled_events: Option<Vec<(String, i64, u64)>>,
    #[serde(with = "rrbin_opt_bytes")]
    pub scoreboard_nbt: Option<Vec<u8>>,
    pub command_storage: Option<Vec<(String, Vec<u8>)>>,
    pub stopwatches_elapsed: Option<BTreeMap<String, i64>>,
    pub cmd_post_effects: Option<Vec<String>>,
    pub guests: Vec<DiskCowGuest>,
    pub levels: Vec<(String, DiskCowLevel)>,
    pub mob_players: Option<Vec<(u32, u32)>>,
    pub client_using: Option<(usize, u32)>,
    pub client_use_duration: i32,
    pub client_crossbow_sounds: [bool; 2],
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskServerSegPayload {
    pub seg_id: u64,
    pub branch_id: u32,
    pub parent_seg_id: u64,
    pub is_keyframe: bool,
    pub start_tick: i64,
    pub end_tick: i64,
    pub dim_table: Vec<String>,
    pub sealed_mob_patches_blob: Option<(Vec<u8>, usize)>,
    pub section_pool: Vec<DiskSectionData>,
    pub header_chunks: Vec<(String, Vec<((i32, i32), DiskPooledChunk)>)>,
    pub header_chunk_block_ticks: Vec<(String, Vec<DiskChunkTicksEntry>)>,
    pub header_chunk_fluid_ticks: Vec<(String, Vec<DiskChunkTicksEntry>)>,
    pub header_block_entities: Vec<(String, Vec<([i32; 3], String, Vec<u8>)>)>,
    pub header_mobs: Vec<(String, Vec<DiskMobFull>)>,
    pub header_persist_raw: Vec<(String, Vec<(u32, Vec<u8>)>)>,
    pub header_persist_uuids: Vec<(String, Vec<(u32, [i32; 4])>)>,
    pub header_inhabited: Vec<(String, Vec<((i32, i32), i64)>)>,
    pub ticks: Vec<DiskServerTick>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskEntitiesBundle {
    pub mobs: Vec<DiskMobFull>,
    pub dropped: Vec<(u32, Vec<u8>, DiskItemRtEntry)>,
    pub orbs: Vec<(u32, Vec<u8>, u32)>,
    pub projectiles: Vec<DiskProjectileServer>,
    pub boats: Vec<DiskBoatServer>,
    pub carts: Vec<DiskCartServer>,
    pub tnts: Vec<DiskTntServer>,
    pub falling: Vec<DiskFallingServer>,
    pub paintings: Vec<(u32, Vec<u8>, [i32; 3], u8, String, i32, i32, u32)>,
    pub item_frames: Vec<(u32, [i32; 3], u8, bool, Option<Vec<u8>>, i8, f32)>,
    pub armor_stands: Vec<(u32, Vec<u8>, [f64; 3], f32, f32)>,
    pub cushions: Vec<(u32, [f64; 3], [i32; 3], f32, u8)>,
    pub others: Vec<DiskOtherEntityEntry>,
    pub crystals: Vec<DiskCrystalEntry>,
    pub tridents: Vec<(u32, Vec<u8>, [f64; 3], i32, bool, u32, Option<u32>)>,
    pub rockets: Vec<(u32, Vec<u8>, bool, Option<u32>, Option<(bool, u32)>, Option<u32>)>,
    pub breath_clouds: Vec<DiskBreathEntry>,
    pub fangs: Vec<DiskFangsEntry>,
    pub ominous_spawners: Vec<(u32, Vec<u8>)>,
    pub persist_uuids: Vec<(u32, [i32; 4])>,
    pub persist_raw: Vec<(u32, Vec<u8>)>,
    pub persist_passenger_slots: Vec<(u32, Vec<(bool, u32, Option<Vec<u8>>)>)>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiskUnloadedEntry {
    pub dim: String,
    pub cx: i32,
    pub cz: i32,
    pub tick: i64,
    pub chunk: DiskPooledChunk,
    pub block_entities: Vec<([i32; 3], String, Vec<u8>)>,
    pub block_names: Vec<([i32; 3], Vec<u8>)>,
    pub entities: DiskEntitiesBundle,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskServerUnloadedPayload {
    pub section_pool: Vec<DiskSectionData>,
    pub baselines: Vec<DiskUnloadedEntry>,
    pub last_seen: Vec<(String, i32, i32, Option<DiskPooledChunk>)>,
    pub last_modified_tick: Vec<(String, i32, i32, i64)>,
    pub history: Vec<DiskUnloadedEntry>,
    pub unloaded_set: Vec<(String, i32, i32)>,
    pub region_first_seen: Vec<(String, i64)>,
    pub regions_initialized: bool,
}
