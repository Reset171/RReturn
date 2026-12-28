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
pub const SCRUB_DISK_FORMAT_VER: u16 = 12;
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
    BlockUniform(u32),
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
    #[serde(default)]
    pub postprocess: Vec<[i32; 3]>,
    #[serde(default)]
    pub structure_refs: Vec<(String, (i32, i32))>,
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
    pub uuid: Option<[i32; 4]>,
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
    pub fire_ticks: i32,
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
    pub owner_uuid: Option<[i32; 4]>,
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
    pub attack_ticks: i32,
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

