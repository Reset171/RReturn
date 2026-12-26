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
use super::scrub_disk_codec::disk_full_to_mob;
use super::scrub_disk_types::{
    DiskClientContinuityTick, DiskClientFrame, DiskClientSegBlocks, DiskClientSegFull,
    DiskClientSegMeta, DiskClientTickBlocks, DiskMobFull, DiskParticleTemplate,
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


pub const MAX_SCRUB_TICKS: usize = 24_000;
const SECTION_SWAP_THRESHOLD: usize = 256;
const MAX_UNLOADED_PREVIEW_CHUNKS: usize = 256;

#[derive(Clone, Copy, Debug)]
pub struct BlockDeltaRecord {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub old_state: u32,
    pub new_state: u32,
}

#[derive(Clone)]
pub struct SectionSwapDelta {
    pub cx: i32,
    pub cz: i32,
    pub s_idx: usize,
    pub old_section: Arc<Section>,
    pub new_section: Arc<Section>,
}

#[derive(Clone)]
pub struct BiomeDeltaRecord {
    pub cx: i32,
    pub cz: i32,
    pub s_idx: usize,
    pub old_section: Arc<Section>,
    pub new_section: Arc<Section>,
}

#[derive(Clone)]
pub struct LightDeltaRecord {
    pub cx: i32,
    pub cz: i32,
    pub s_idx: usize,
    pub old_section: Arc<Section>,
    pub new_section: Arc<Section>,
}

#[derive(Clone, Copy, Debug)]
pub struct BreakProgressRecord {
    pub breaker: i32,
    pub pos: [i32; 3],
    pub stage: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct ArmSwingRecord {
    pub swinging: bool,
    pub hand: u8,
    pub animation: f32,
    pub old_animation: f32,
    pub ticks: i32,
    pub duration: i32,
    pub height_main: f32,
    pub height_off: f32,
}

#[derive(Clone)]
pub enum MobPoseFrameRef {
    Inline(Vec<MobPoseRecord>),
    RrtlSealed { segment_id: u64, offset: usize },
}

#[derive(Clone, Copy, Debug)]
pub struct EntityPoseRecord {
    pub id: u32,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub extra_i32: i32,
    pub extra_u16: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct HookVisualRecord {
    pub id: u32,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub nibble: i32,
    pub bobbing: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct SpawnerSpinRecord {
    pub pos: [i32; 3],
    pub spin: f64,
    pub o_spin: f64,
    pub client_delay: i32,
}

#[derive(Clone, Debug)]
pub struct SoundRecord {
    pub identifier: String,
    pub sound_key: Option<String>,
    pub position: [f64; 3],
    pub relative: bool,
    pub volume: f32,
    pub pitch: f32,
    pub attenuation_distance: i32,
    pub looping: bool,
}

#[derive(Clone)]
pub enum ParticleFrameRef {
    Inline(Vec<ParticleTickState>),
    RrtlSealed { segment_id: u64, offset: usize },
}

#[derive(Clone)]
pub struct TickHistoryFrame {
    pub game_time: i64,
    pub dim: Dim,
    pub day_time: i64,
    pub weather: Weather,
    pub border: Arc<WorldBorder>,
    pub boss_overlay: BossOverlay,
    pub sculk_darkness: (f32, f32),
    pub flash: u32,
    pub be_anims: Arc<BlockEntityAnims>,
    pub spawner_spins: Vec<SpawnerSpinRecord>,
    pub moving_pistons: Vec<([i32; 3], MovingPistonState)>,
    pub player_pos: [f64; 3],
    pub player_yaw: f32,
    pub player_pitch: f32,
    pub player_selected: usize,
    pub player_inventory: Arc<Vec<Option<ItemStack>>>,
    pub player_armor: Arc<[Option<ItemStack>; 4]>,
    pub player_offhand: Arc<Option<ItemStack>>,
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
    pub player_experience: Experience,
    pub player_acting_abilities: Option<PlayerAbilities>,
    pub player_abilities: (bool, bool, bool, bool, f32),
    pub mobs: MobPoseFrameRef,
    pub items: Vec<EntityPoseRecord>,
    pub orbs: Vec<EntityPoseRecord>,
    pub tnts: Vec<EntityPoseRecord>,
    pub falling: Vec<EntityPoseRecord>,
    pub boats: Vec<EntityPoseRecord>,
    pub carts: Vec<EntityPoseRecord>,
    pub projectiles: Vec<EntityPoseRecord>,
    pub tridents: Vec<EntityPoseRecord>,
    pub rockets: Vec<EntityPoseRecord>,
    pub crystals: Vec<EntityPoseRecord>,
    pub paintings: Arc<Vec<Painting>>,
    pub item_frames: Arc<Vec<ItemFrame>>,
    pub armor_stands: Arc<Vec<ArmorStand>>,
    pub cushions: Arc<Vec<Cushion>>,
    pub others: Arc<Vec<OtherEntity>>,
    pub dragon: Option<DragonSnapshot>,
    pub breath_clouds: Arc<Vec<BreathSnapshot>>,
    pub fangs: Arc<Vec<super::super::fangs::Fangs>>,
    pub thrown_potions: Vec<(u32, [f64; 3], [f64; 3], u32)>,
    pub hook: Option<HookVisualRecord>,
    pub block_deltas: Vec<BlockDeltaRecord>,
    pub section_swaps: Vec<SectionSwapDelta>,
    pub biome_deltas: Vec<BiomeDeltaRecord>,
    pub light_deltas: Vec<LightDeltaRecord>,
    pub break_progress: Vec<BreakProgressRecord>,
    pub arm_swing: ArmSwingRecord,
    pub particles: ParticleFrameRef,
    pub elder_guardians: Vec<i32>,
    pub sounds: Vec<SoundRecord>,
    pub fov_modifier: f32,
    pub avatar_walk_dist: f32,
    pub avatar_bob: f32,
    pub player_sprinting: bool,
    pub player_hurt_time: i32,
    pub player_hurt_dir: f32,
    pub carried: Arc<Option<ItemStack>>,
    pub inv_drag: Option<(i32, Vec<usize>)>,
    pub craft_grid: Arc<Vec<Option<ItemStack>>>,
    pub ender_items: Arc<Vec<Option<ItemStack>>>,
    pub visible_hands: Arc<[(usize, Option<ItemStack>); 2]>,
    pub hands_replaced: [bool; 2],
    pub cursor_pos: [f32; 2],
    pub pointer_captured: bool,
    pub ui: Arc<ClientUiSnapshot>,
    pub open_container_bes: Option<Arc<Vec<((i32, i32, i32), BlockEntity)>>>,
    pub visual_fx: Arc<ClientVisualFxSnapshot>,
}

fn opt_arc_ptr_eq<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

pub fn mob_template_visuals_match(a: &Mob, b: &Mob) -> bool {
    (Arc::ptr_eq(&a.kind, &b.kind) || a.kind.id == b.kind.id)
        && a.skin == b.skin
        && a.slim == b.slim
        && a.cape == b.cape
        && opt_arc_ptr_eq(&a.skin_3d, &b.skin_3d)
        && a.profile == b.profile
        && a.custom_name == b.custom_name
        && a.name_visible == b.name_visible
        && a.custom_name_text.as_ref().map(|t| t.plain())
            == b.custom_name_text.as_ref().map(|t| t.plain())
        && a.invisible == b.invisible
        && a.glowing == b.glowing
        && (a.fire_ticks > 0) == (b.fire_ticks > 0)
        && (a.ticks_frozen > 0) == (b.ticks_frozen > 0)
        && a.standing_on == b.standing_on
        && a.extra.model_scale.to_bits() == b.extra.model_scale.to_bits()
        && a.extra.crouching == b.extra.crouching
        && a.extra.avatar_pose == b.extra.avatar_pose
        && a.extra.pose == b.extra.pose
        && a.extra.synced_pose == b.extra.synced_pose
        && a.extra.sprinting == b.extra.sprinting
        && a.extra.passenger == b.extra.passenger
        && (a.extra.age < 0) == (b.extra.age < 0)
        && a.extra.age_locked == b.extra.age_locked
        && a.extra.variant == b.extra.variant
        && a.extra.variant2 == b.extra.variant2
        && a.extra.variant3 == b.extra.variant3
        && a.extra.profession == b.extra.profession
        && a.extra.villager_level == b.extra.villager_level
        && a.extra.color == b.extra.color
        && a.extra.sheared == b.extra.sheared
        && a.extra.equipment == b.extra.equipment
        && a.extra.gear == b.extra.gear
        && a.extra.chested == b.extra.chested
        && a.extra.tame == b.extra.tame
        && a.extra.sitting == b.extra.sitting
        && a.extra.sitting_pose == b.extra.sitting_pose
        && a.extra.owner == b.extra.owner
        && a.extra.size == b.extra.size
        && a.extra.carried == b.extra.carried
        && a.extra.charged == b.extra.charged
        && a.extra.adopted_body == b.extra.adopted_body
        && a.extra.using_item == b.extra.using_item
        && a.extra.using_off_hand == b.extra.using_off_hand
        && a.extra.use_animation == b.extra.use_animation
        && a.extra.held_arm_pose == b.extra.held_arm_pose
        && a.extra.fall_flying == b.extra.fall_flying
        && a.extra.auto_spin_attack == b.extra.auto_spin_attack
        && a.extra.stuck == b.extra.stuck
        && a.extra.shoulder_parrots == b.extra.shoulder_parrots
        && a.extra.main_hand_left == b.extra.main_hand_left
        && a.extra.hidden_model_parts == b.extra.hidden_model_parts
        && a.extra.spectator == b.extra.spectator
        && a.extra.swing_right_arm == b.extra.swing_right_arm
        && a.extra.swing_stab == b.extra.swing_stab
        && a.extra.flag == b.extra.flag
        && a.extra.flag2 == b.extra.flag2
        && a.extra.ints == b.extra.ints
        && a.extra.scratch == b.extra.scratch
        && a.extra.counter == b.extra.counter
        && a.extra.counter2 == b.extra.counter2
        && a.extra.mount == b.extra.mount
        && a.extra.rider == b.extra.rider
        && a.extra.left_handed == b.extra.left_handed
        && a.extra.screaming == b.extra.screaming
        && a.extra.lost_horns == b.extra.lost_horns
        && a.extra.axolotl.playing_dead == b.extra.axolotl.playing_dead
        && a.extra.description == b.extra.description
        && a.extra.immovable == b.extra.immovable
        && a.extra.effect_particles.len() == b.extra.effect_particles.len()
        && a.extra.effect_ambient == b.extra.effect_ambient
}

pub fn sync_mob_appearance_from_template(dst: &mut Mob, tpl: &Mob) {
    if mob_template_visuals_match(dst, tpl) {
        return;
    }
    dst.kind = Arc::clone(&tpl.kind);
    dst.skin = tpl.skin.clone();
    dst.slim = tpl.slim;
    dst.cape = tpl.cape.clone();
    dst.skin_3d = tpl.skin_3d.clone();
    dst.profile = tpl.profile.clone();
    dst.custom_name = tpl.custom_name.clone();
    dst.custom_name_text = tpl.custom_name_text.clone();
    dst.name_visible = tpl.name_visible;
    dst.invisible = tpl.invisible;
    dst.glowing = tpl.glowing;
    dst.fire_ticks = tpl.fire_ticks;
    dst.ticks_frozen = tpl.ticks_frozen;
    dst.standing_on = tpl.standing_on.clone();
    dst.extra.model_scale = tpl.extra.model_scale;
    dst.extra.crouching = tpl.extra.crouching;
    dst.extra.avatar_pose = tpl.extra.avatar_pose;
    dst.extra.pose = tpl.extra.pose;
    dst.extra.synced_pose = tpl.extra.synced_pose;
    dst.extra.sprinting = tpl.extra.sprinting;
    dst.extra.passenger = tpl.extra.passenger;
    dst.extra.age = tpl.extra.age;
    dst.extra.age_locked = tpl.extra.age_locked;
    dst.extra.variant = tpl.extra.variant;
    dst.extra.variant2 = tpl.extra.variant2;
    dst.extra.variant3 = tpl.extra.variant3;
    dst.extra.profession = tpl.extra.profession.clone();
    dst.extra.villager_level = tpl.extra.villager_level;
    dst.extra.color = tpl.extra.color;
    dst.extra.sheared = tpl.extra.sheared;
    dst.extra.equipment = tpl.extra.equipment.clone();
    dst.extra.gear = tpl.extra.gear.clone();
    dst.extra.chested = tpl.extra.chested;
    dst.extra.tame = tpl.extra.tame;
    dst.extra.sitting = tpl.extra.sitting;
    dst.extra.sitting_pose = tpl.extra.sitting_pose;
    dst.extra.owner = tpl.extra.owner;
    dst.extra.size = tpl.extra.size;
    dst.extra.carried = tpl.extra.carried;
    dst.extra.charged = tpl.extra.charged;
    dst.extra.adopted_body = tpl.extra.adopted_body.clone();
    dst.extra.using_item = tpl.extra.using_item;
    dst.extra.using_off_hand = tpl.extra.using_off_hand;
    dst.extra.use_animation = tpl.extra.use_animation;
    dst.extra.held_arm_pose = tpl.extra.held_arm_pose.clone();
    dst.extra.fall_flying = tpl.extra.fall_flying;
    dst.extra.auto_spin_attack = tpl.extra.auto_spin_attack;
    dst.extra.stuck = tpl.extra.stuck.clone();
    dst.extra.shoulder_parrots = tpl.extra.shoulder_parrots;
    dst.extra.main_hand_left = tpl.extra.main_hand_left;
    dst.extra.hidden_model_parts = tpl.extra.hidden_model_parts;
    dst.extra.spectator = tpl.extra.spectator;
    dst.extra.swing_right_arm = tpl.extra.swing_right_arm;
    dst.extra.swing_stab = tpl.extra.swing_stab;
    dst.extra.flag = tpl.extra.flag;
    dst.extra.flag2 = tpl.extra.flag2;
    dst.extra.ints = tpl.extra.ints;
    dst.extra.scratch = tpl.extra.scratch;
    dst.extra.counter = tpl.extra.counter;
    dst.extra.counter2 = tpl.extra.counter2;
    dst.extra.mount = tpl.extra.mount;
    dst.extra.rider = tpl.extra.rider;
    dst.extra.left_handed = tpl.extra.left_handed;
    dst.extra.screaming = tpl.extra.screaming;
    dst.extra.lost_horns = tpl.extra.lost_horns;
    dst.extra.axolotl.playing_dead = tpl.extra.axolotl.playing_dead;
    dst.extra.description = tpl.extra.description.clone();
    dst.extra.immovable = tpl.extra.immovable;
    dst.extra.effect_particles = tpl.extra.effect_particles.clone();
    dst.extra.effect_ambient = tpl.extra.effect_ambient;
}

pub enum MobTemplateSlot {
    Live(Mob),
    DiskRaw(Box<DiskMobFull>),
}

#[derive(Default)]
pub struct PreviewEntityPool {
    pub mob_templates: Vec<Option<MobTemplateSlot>>,
    pub mob_template_ticks: Vec<(i64, i64)>,
    pub mob_latest: FxHashMap<u32, u32>,
    pub dropped: FxHashMap<u32, ItemEntity>,
    pub orbs: FxHashMap<u32, ExperienceOrb>,
    pub tnts: FxHashMap<u32, PrimedTnt>,
    pub falling: FxHashMap<u32, FallingBlock>,
    pub boats: FxHashMap<u32, Boat>,
    pub carts: FxHashMap<u32, Minecart>,
    pub projectiles: FxHashMap<u32, horizon_client::projectiles::Projectile>,
    pub crystals: FxHashMap<u32, Crystal>,
    pub tridents: FxHashMap<u32, TridentSnapshot>,
    pub rockets: FxHashMap<u32, RocketSnapshot>,
    pub thrown_potions: ThrownPotionsSnapshot,
    pub entity_last_tick: HashMap<(u8, u32), i64>,
}

impl PreviewEntityPool {
    pub fn clear(&mut self) {
        self.mob_templates.clear();
        self.mob_template_ticks.clear();
        self.mob_latest.clear();
        self.dropped.clear();
        self.orbs.clear();
        self.tnts.clear();
        self.falling.clear();
        self.boats.clear();
        self.carts.clear();
        self.projectiles.clear();
        self.crystals.clear();
        self.tridents.clear();
        self.rockets.clear();
        self.thrown_potions.clear();
        self.entity_last_tick.clear();
    }

    pub fn get_mob_template(&self, idx: u32) -> Option<&Mob> {
        match self.mob_templates.get(idx as usize) {
            Some(Some(MobTemplateSlot::Live(m))) => Some(m),
            _ => None,
        }
    }

    pub fn resolve_mob_template(&mut self, idx: u32, game: &Game<'_>) -> Option<&Mob> {
        let slot = self.mob_templates.get_mut(idx as usize)?.as_mut()?;
        if let MobTemplateSlot::DiskRaw(raw) = slot {
            let decoded = disk_full_to_mob(raw, game, true)?;
            *slot = MobTemplateSlot::Live(decoded);
        }
        match slot {
            MobTemplateSlot::Live(m) => Some(m),
            MobTemplateSlot::DiskRaw(_) => None,
        }
    }

    pub fn pool_live_counts(&self) -> (usize, usize) {
        let mobs = self.mob_templates.iter().filter(|o| o.is_some()).count();
        let ents = self.dropped.len()
            + self.orbs.len()
            + self.tnts.len()
            + self.falling.len()
            + self.boats.len()
            + self.carts.len()
            + self.projectiles.len()
            + self.crystals.len()
            + self.tridents.len()
            + self.rockets.len();
        (mobs, ents)
    }

    pub fn gc_unused(
        &mut self,
        min_tick: i64,
        max_tick: i64,
        frames: &VecDeque<TickHistoryFrame>,
        has_disk: bool,
    ) {
        if frames.is_empty() && !has_disk {
            self.clear();
            return;
        }
        for (slot, span) in self
            .mob_templates
            .iter_mut()
            .zip(self.mob_template_ticks.iter_mut())
        {
            if slot.is_some() {
                if span.1 < min_tick || span.0 > max_tick {
                    *slot = None;
                } else if span.1 > max_tick {
                    span.1 = max_tick;
                }
            }
        }
        let templates = &self.mob_templates;
        self.mob_latest
            .retain(|_, idx| templates.get(*idx as usize).and_then(|o| o.as_ref()).is_some());

        let mut live_items = HashSet::new();
        let mut live_orbs = HashSet::new();
        let mut live_tnts = HashSet::new();
        let mut live_falling = HashSet::new();
        let mut live_boats = HashSet::new();
        let mut live_carts = HashSet::new();
        let mut live_proj = HashSet::new();
        let mut live_crystals = HashSet::new();
        let mut live_tridents = HashSet::new();
        let mut live_rockets = HashSet::new();
        for f in frames {
            for e in &f.items {
                live_items.insert(e.id);
            }
            for e in &f.orbs {
                live_orbs.insert(e.id);
            }
            for e in &f.tnts {
                live_tnts.insert(e.id);
            }
            for e in &f.falling {
                live_falling.insert(e.id);
            }
            for e in &f.boats {
                live_boats.insert(e.id);
            }
            for e in &f.carts {
                live_carts.insert(e.id);
            }
            for e in &f.projectiles {
                live_proj.insert(e.id);
            }
            for e in &f.crystals {
                live_crystals.insert(e.id);
            }
            for e in &f.tridents {
                live_tridents.insert(e.id);
            }
            for e in &f.rockets {
                live_rockets.insert(e.id);
            }
        }
        let last = &self.entity_last_tick;
        let keep = |kind: u8, id: u32, live: &HashSet<u32>| -> bool {
            live.contains(&id)
                || (has_disk
                    && last
                        .get(&(kind, id))
                        .is_some_and(|&t| t >= min_tick && t <= max_tick))
        };
        self.dropped.retain(|id, _| keep(0, *id, &live_items));
        self.orbs.retain(|id, _| keep(1, *id, &live_orbs));
        self.tnts.retain(|id, _| keep(2, *id, &live_tnts));
        self.falling.retain(|id, _| keep(3, *id, &live_falling));
        self.boats.retain(|id, _| keep(4, *id, &live_boats));
        self.carts.retain(|id, _| keep(5, *id, &live_carts));
        self.projectiles.retain(|id, _| keep(6, *id, &live_proj));
        self.crystals.retain(|id, _| keep(7, *id, &live_crystals));
        self.tridents.retain(|id, _| keep(8, *id, &live_tridents));
        self.rockets.retain(|id, _| keep(9, *id, &live_rockets));
        self.entity_last_tick
            .retain(|_, t| *t >= min_tick && *t <= max_tick);
    }

    pub fn observe_mob(&mut self, m: &Mob, now_tick: i64, game: &Game<'_>) -> u32 {
        if let Some(&idx) = self.mob_latest.get(&m.id)
            && let Some(Some(slot)) = self.mob_templates.get_mut(idx as usize)
        {
            if let MobTemplateSlot::DiskRaw(raw) = slot
                && let Some(decoded) = disk_full_to_mob(raw, game, true)
            {
                *slot = MobTemplateSlot::Live(decoded);
            }
            if let MobTemplateSlot::Live(existing) = slot
                && mob_template_visuals_match(existing, m)
            {
                if let Some(span) = self.mob_template_ticks.get_mut(idx as usize) {
                    if now_tick < span.0 {
                        span.0 = now_tick;
                    }
                    if now_tick > span.1 {
                        span.1 = now_tick;
                    }
                }
                return idx;
            }
        }
        let idx = self.mob_templates.len() as u32;
        self.mob_templates
            .push(Some(MobTemplateSlot::Live(m.clone())));
        self.mob_template_ticks.push((now_tick, now_tick));
        self.mob_latest.insert(m.id, idx);
        idx
    }

    pub fn observe(&mut self, game: &Game<'_>, now_tick: i64) {
        for m in game.mobs.iter() {
            if !m.removed {
                self.observe_mob(m, now_tick, game);
            }
        }
        for d in game.dropped.iter() {
            self.entity_last_tick.insert((0, d.id), now_tick);
            match self.dropped.get_mut(&d.id) {
                Some(existing) => {
                    if existing.stack != d.stack {
                        *existing = d.clone();
                    }
                }
                None => {
                    self.dropped.insert(d.id, d.clone());
                }
            }
        }
        for o in game.orbs.iter() {
            self.entity_last_tick.insert((1, o.id), now_tick);
            match self.orbs.get_mut(&o.id) {
                Some(existing) => {
                    if existing.value != o.value {
                        *existing = o.clone();
                    }
                }
                None => {
                    self.orbs.insert(o.id, o.clone());
                }
            }
        }
        for t in game.tnts.iter() {
            self.entity_last_tick.insert((2, t.id), now_tick);
            self.tnts.entry(t.id).or_insert_with(|| t.clone());
        }
        for f in game.falling.iter() {
            self.entity_last_tick.insert((3, f.id), now_tick);
            self.falling.entry(f.id).or_insert_with(|| (**f).clone());
        }
        for b in game.boats.iter() {
            self.entity_last_tick.insert((4, b.id), now_tick);
            self.boats.entry(b.id).or_insert_with(|| b.clone());
        }
        for c in game.carts.iter() {
            self.entity_last_tick.insert((5, c.id), now_tick);
            self.carts.entry(c.id).or_insert_with(|| c.clone());
        }
        for p in game.creatures.projectiles.iter() {
            self.entity_last_tick.insert((6, p.id), now_tick);
            self.projectiles.entry(p.id).or_insert_with(|| p.clone());
        }
        for c in game.crystals.iter() {
            self.entity_last_tick.insert((7, c.id), now_tick);
            self.crystals.entry(c.id).or_insert_with(|| c.clone());
        }
        let registry = game.pack.assets.registry;
        for t in game.tridents.iter() {
            self.entity_last_tick.insert((8, t.id), now_tick);
            self.tridents.entry(t.id).or_insert_with(|| {
                let uuid = game.persist.uuids.get(&t.id).copied().unwrap_or([0; 4]);
                let raw = game.persist.raw.get(&t.id);
                TridentSnapshot {
                    join: t.join,
                    id: t.id,
                    nbt: t.to_nbt(uuid, registry, raw),
                    previous: t.previous,
                    in_ground_time: t.in_ground_time,
                    no_physics: t.no_physics,
                    owner: t.owner,
                    guest: t.guest,
                }
            });
        }
        for r in game.rockets.iter() {
            self.entity_last_tick.insert((9, r.id), now_tick);
            self.rockets.entry(r.id).or_insert_with(|| {
                let uuid = game.persist.uuids.get(&r.id).copied().unwrap_or([0; 4]);
                let raw = game.persist.raw.get(&r.id);
                RocketSnapshot {
                    id: r.id,
                    nbt: r.to_nbt(uuid, None, raw),
                    attached: r.attached,
                    guest: r.guest,
                    owner: r.owner,
                    attached_to: r.attached_to,
                }
            });
        }
        let current_potions = game.potions.rreturn_capture_thrown();
        if !current_potions.is_empty() {
            self.thrown_potions.merge_from(&current_potions);
        }
    }
}

