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

use super::snapshot_mob_ai::*;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskMobExtra {
    pub prev_bits: [u64; 3],
    pub vel_bits: [u64; 3],
    pub rot_bits: [u32; 8],
    pub flags: [bool; 13],
    pub hurt_time: i32,
    pub invulnerable_time: i32,
    pub death_time: i32,
    pub impulse_grace_time: i32,
    pub limb_bits: [u32; 3],
    pub fall_distance_bits: u64,
    pub stuck_bits: [u64; 3],
    pub absorption_bits: u32,
    pub dealt_absorbed: i32,
    pub anim_floats: [u32; 7],
    pub anim_v: [u32; 8],
    pub anim_vo: [u32; 8],
    pub fluid_water_bits: u64,
    pub fluid_lava_bits: u64,
    pub fluid_flags: [bool; 4],
    pub ai_floats: [u32; 4],
    pub ai_ints: [i32; 5],
    pub ai_u32: u32,
    pub ai_bools: [bool; 5],
    pub supporting: Option<[i32; 3]>,
    pub section_seq: Option<([i32; 3], u64)>,
    pub controls: Option<DiskMobControls>,
    pub bee: Option<DiskBeeExtra>,
    pub home: Option<([i32; 3], i32)>,
    pub ai_paused: bool,
    pub goal_disabled: [u8; 2],
    pub last_hurt_by_time: i32,
    pub last_hurt_by_ref: Option<[i32; 4]>,
    pub malus: Vec<Option<u32>>,
    pub steps: Option<DiskMobSteps>,
    pub nav: Option<DiskNavState>,
    pub target: Option<DiskWho>,
    pub last_hurt_by: Option<DiskWho>,
    pub seen_cache: Vec<(DiskWho, bool)>,
    pub pushed: Vec<u32>,
    pub angry_at: Option<DiskWho>,
    pub piglin: Option<DiskPiglinMemories>,
    pub raider: Option<DiskRaiderState>,
    pub ext: Option<DiskMobExtended>,
}

impl DiskMobExtra {
    pub fn from_mob(m: &Mob) -> Self {
        Self {
            prev_bits: [m.previous.x.to_bits(), m.previous.y.to_bits(), m.previous.z.to_bits()],
            vel_bits: [m.velocity.x.to_bits(), m.velocity.y.to_bits(), m.velocity.z.to_bits()],
            rot_bits: [
                m.yaw.to_bits(),
                m.previous_yaw.to_bits(),
                m.body_yaw.to_bits(),
                m.previous_body_yaw.to_bits(),
                m.head_yaw.to_bits(),
                m.previous_head_yaw.to_bits(),
                m.head_pitch.to_bits(),
                m.previous_head_pitch.to_bits(),
            ],
            flags: [
                m.on_ground,
                m.horizontal_collision,
                m.vertical_collision_below,
                m.needs_sync,
                m.sync_position,
                m.was_eye_in_water,
                m.first_tick,
                m.climbing,
                m.on_climbable,
                m.in_powder_snow,
                m.no_gravity,
                m.no_physics,
                m.effects_dirty,
            ],
            hurt_time: m.hurt_time,
            invulnerable_time: m.invulnerable_time,
            death_time: m.death_time,
            impulse_grace_time: m.impulse_grace_time,
            limb_bits: [
                m.limb_position.to_bits(),
                m.limb_speed.to_bits(),
                m.previous_limb_speed.to_bits(),
            ],
            fall_distance_bits: m.fall_distance.to_bits(),
            stuck_bits: [
                m.stuck_multiplier.x.to_bits(),
                m.stuck_multiplier.y.to_bits(),
                m.stuck_multiplier.z.to_bits(),
            ],
            absorption_bits: m.absorption.to_bits(),
            dealt_absorbed: m.dealt_absorbed,
            anim_floats: [
                m.anim.attack_anim.to_bits(),
                m.anim.attack_anim_o.to_bits(),
                m.anim.flap.to_bits(),
                m.anim.flap_o.to_bits(),
                m.anim.flap_speed.to_bits(),
                m.anim.flap_speed_o.to_bits(),
                m.anim.flapping.to_bits(),
            ],
            anim_v: m.anim.v.map(f32::to_bits),
            anim_vo: m.anim.vo.map(f32::to_bits),
            fluid_water_bits: m.fluids.water.to_bits(),
            fluid_lava_bits: m.fluids.lava.to_bits(),
            fluid_flags: [
                m.fluids.in_water,
                m.fluids.in_lava,
                m.fluids.eye_in_water,
                m.fluids.eye_in_lava,
            ],
            ai_floats: [
                m.ai.xxa.to_bits(),
                m.ai.yya.to_bits(),
                m.ai.zza.to_bits(),
                m.ai.speed.to_bits(),
            ],
            ai_ints: [
                m.ai.no_jump_delay,
                m.ai.no_action_time,
                m.ai.swing_time,
                m.ai.swing_duration,
                m.ai.last_hurt_by_player,
            ],
            ai_u32: m.ai.dab_turns,
            ai_bools: [
                m.ai.jump,
                m.ai.jumping,
                m.ai.aggressive,
                m.ai.panicking,
                m.ai.swinging,
            ],
            supporting: m.supporting,
            section_seq: Some((m.extra.section, m.extra.section_seq)),
            controls: Some(DiskMobControls {
                mov_wanted_bits: m.ai.mov.wanted.map(f64::to_bits),
                mov_speed_bits: m.ai.mov.speed_modifier.to_bits(),
                mov_strafe_bits: [
                    m.ai.mov.strafe_forwards.to_bits(),
                    m.ai.mov.strafe_right.to_bits(),
                ],
                mov_op: match m.ai.mov.operation {
                    horizon_client::mobs::control::Operation::Wait => 0,
                    horizon_client::mobs::control::Operation::MoveTo => 1,
                    horizon_client::mobs::control::Operation::Strafe => 2,
                    horizon_client::mobs::control::Operation::Jumping => 3,
                },
                mov_kind: Some(DiskMoveKind::from_mov(m.ai.mov.kind)),
                look_wanted_bits: m.ai.look.wanted.map(f64::to_bits),
                look_rot_bits: [
                    m.ai.look.y_max_rot_speed.to_bits(),
                    m.ai.look.x_max_rot_angle.to_bits(),
                ],
                look_cooldown: m.ai.look.cooldown,
                look_kind: Some(DiskLookKind::from_look(m.ai.look.kind)),
            }),
            bee: m.extra.bee.as_deref().map(DiskBeeExtra::from_bee),
            home: m.ai.home,
            ai_paused: m.ai.ai_paused,
            goal_disabled: [m.ai.goals.disabled, m.ai.targets.disabled],
            last_hurt_by_time: m.ai.last_hurt_by_time,
            last_hurt_by_ref: m.ai.last_hurt_by_ref,
            malus: if m.ai.malus.iter().any(Option::is_some) {
                m.ai.malus.iter().map(|v| v.map(f32::to_bits)).collect()
            } else {
                Vec::new()
            },
            steps: Some(DiskMobSteps {
                floats_bits: [
                    m.ai.steps.move_dist.to_bits(),
                    m.ai.steps.fly_dist.to_bits(),
                    m.ai.steps.next_step.to_bits(),
                    m.ai.steps.next_flap.to_bits(),
                ],
                gallop: m.ai.steps.gallop,
            }),
            nav: Some(DiskNavState {
                path: m.ai.nav.path.as_ref().map(DiskPath::from_path),
                pending_path: m.ai.pending_path.as_ref().map(DiskPath::from_path),
                target_pos: m.ai.nav.target_pos,
                speed_modifier_bits: m.ai.nav.speed_modifier.to_bits(),
                max_distance_to_waypoint_bits: m.ai.nav.max_distance_to_waypoint.to_bits(),
                max_visited_multiplier_bits: m.ai.nav.max_visited_multiplier.to_bits(),
                required_path_length_bits: m.ai.nav.required_path_length.to_bits(),
                max_visited_nodes: m.ai.nav.max_visited_nodes,
                bools: [
                    m.ai.nav.stuck,
                    m.ai.nav.can_float,
                    m.ai.nav.can_open_doors,
                    m.ai.nav.can_pass_doors,
                    m.ai.nav.can_walk_over_fences,
                    m.ai.nav.avoid_sun,
                    m.ai.nav.below_surface,
                ],
            }),
            target: m.ai.target.map(DiskWho::from_who),
            last_hurt_by: m.ai.last_hurt_by.map(DiskWho::from_who),
            seen_cache: m
                .ai
                .seen_cache
                .iter()
                .map(|&(w, b)| (DiskWho::from_who(w), b))
                .collect(),
            pushed: m.pushed.clone(),
            angry_at: m.extra.angry_at.map(DiskWho::from_who),
            piglin: DiskPiglinMemories::from_memories(&m.extra.piglin),
            raider: m.extra.raider.as_deref().map(DiskRaiderState::from_state),
            ext: DiskMobExtended::from_mob(m),
        }
    }

    pub fn apply_to_mob(&self, m: &mut Mob) {
        self.apply_to_mob_with_orig(m, m.id);
    }

    pub fn apply_to_mob_with_orig(&self, m: &mut Mob, orig_id: u32) {
        m.previous = Vec3::new(
            f64::from_bits(self.prev_bits[0]),
            f64::from_bits(self.prev_bits[1]),
            f64::from_bits(self.prev_bits[2]),
        );
        m.velocity = Vec3::new(
            f64::from_bits(self.vel_bits[0]),
            f64::from_bits(self.vel_bits[1]),
            f64::from_bits(self.vel_bits[2]),
        );
        m.yaw = f32::from_bits(self.rot_bits[0]);
        m.previous_yaw = f32::from_bits(self.rot_bits[1]);
        m.body_yaw = f32::from_bits(self.rot_bits[2]);
        m.previous_body_yaw = f32::from_bits(self.rot_bits[3]);
        m.head_yaw = f32::from_bits(self.rot_bits[4]);
        m.previous_head_yaw = f32::from_bits(self.rot_bits[5]);
        m.head_pitch = f32::from_bits(self.rot_bits[6]);
        m.previous_head_pitch = f32::from_bits(self.rot_bits[7]);
        m.on_ground = self.flags[0];
        m.horizontal_collision = self.flags[1];
        m.vertical_collision_below = self.flags[2];
        m.needs_sync = self.flags[3];
        m.sync_position = self.flags[4];
        m.was_eye_in_water = self.flags[5];
        m.first_tick = self.flags[6];
        m.climbing = self.flags[7];
        m.on_climbable = self.flags[8];
        m.in_powder_snow = self.flags[9];
        m.no_gravity = self.flags[10];
        m.no_physics = self.flags[11];
        m.effects_dirty = self.flags[12];
        m.hurt_time = self.hurt_time;
        m.invulnerable_time = self.invulnerable_time;
        m.death_time = self.death_time;
        m.impulse_grace_time = self.impulse_grace_time;
        m.limb_position = f32::from_bits(self.limb_bits[0]);
        m.limb_speed = f32::from_bits(self.limb_bits[1]);
        m.previous_limb_speed = f32::from_bits(self.limb_bits[2]);
        m.fall_distance = f64::from_bits(self.fall_distance_bits);
        m.stuck_multiplier = Vec3::new(
            f64::from_bits(self.stuck_bits[0]),
            f64::from_bits(self.stuck_bits[1]),
            f64::from_bits(self.stuck_bits[2]),
        );
        m.absorption = f32::from_bits(self.absorption_bits);
        m.dealt_absorbed = self.dealt_absorbed;
        m.anim.attack_anim = f32::from_bits(self.anim_floats[0]);
        m.anim.attack_anim_o = f32::from_bits(self.anim_floats[1]);
        m.anim.flap = f32::from_bits(self.anim_floats[2]);
        m.anim.flap_o = f32::from_bits(self.anim_floats[3]);
        m.anim.flap_speed = f32::from_bits(self.anim_floats[4]);
        m.anim.flap_speed_o = f32::from_bits(self.anim_floats[5]);
        m.anim.flapping = f32::from_bits(self.anim_floats[6]);
        m.anim.v = self.anim_v.map(f32::from_bits);
        m.anim.vo = self.anim_vo.map(f32::from_bits);
        m.fluids.water = f64::from_bits(self.fluid_water_bits);
        m.fluids.lava = f64::from_bits(self.fluid_lava_bits);
        m.fluids.in_water = self.fluid_flags[0];
        m.fluids.in_lava = self.fluid_flags[1];
        m.fluids.eye_in_water = self.fluid_flags[2];
        m.fluids.eye_in_lava = self.fluid_flags[3];
        m.ai.xxa = f32::from_bits(self.ai_floats[0]);
        m.ai.yya = f32::from_bits(self.ai_floats[1]);
        m.ai.zza = f32::from_bits(self.ai_floats[2]);
        m.ai.speed = f32::from_bits(self.ai_floats[3]);
        m.ai.no_jump_delay = self.ai_ints[0];
        m.ai.no_action_time = self.ai_ints[1];
        m.ai.swing_time = self.ai_ints[2];
        m.ai.swing_duration = self.ai_ints[3];
        m.ai.last_hurt_by_player = self.ai_ints[4];
        m.ai.dab_turns = self.ai_u32;
        m.ai.jump = self.ai_bools[0];
        m.ai.jumping = self.ai_bools[1];
        m.ai.aggressive = self.ai_bools[2];
        m.ai.panicking = self.ai_bools[3];
        m.ai.swinging = self.ai_bools[4];
        m.supporting = self.supporting;
        if let Some((sec, seq)) = self.section_seq {
            m.extra.section = sec;
            m.extra.section_seq = seq;
        }
        if let Some(c) = self.controls {
            m.ai.mov.wanted = c.mov_wanted_bits.map(f64::from_bits);
            m.ai.mov.speed_modifier = f64::from_bits(c.mov_speed_bits);
            m.ai.mov.strafe_forwards = f32::from_bits(c.mov_strafe_bits[0]);
            m.ai.mov.strafe_right = f32::from_bits(c.mov_strafe_bits[1]);
            m.ai.mov.operation = match c.mov_op {
                1 => horizon_client::mobs::control::Operation::MoveTo,
                2 => horizon_client::mobs::control::Operation::Strafe,
                3 => horizon_client::mobs::control::Operation::Jumping,
                _ => horizon_client::mobs::control::Operation::Wait,
            };
            if let Some(mk) = c.mov_kind {
                m.ai.mov.kind = mk.to_mov();
            }
            m.ai.look.wanted = c.look_wanted_bits.map(f64::from_bits);
            m.ai.look.y_max_rot_speed = f32::from_bits(c.look_rot_bits[0]);
            m.ai.look.x_max_rot_angle = f32::from_bits(c.look_rot_bits[1]);
            m.ai.look.cooldown = c.look_cooldown;
            if let Some(lk) = c.look_kind {
                m.ai.look.kind = lk.to_look();
            }
        }
        if let Some(bee_extra) = &self.bee {
            let dst = m.extra.bee.get_or_insert_with(Default::default);
            bee_extra.apply_to_bee(dst);
        }
        m.ai.home = self.home;
        m.ai.ai_paused = self.ai_paused;
        m.ai.goals.disabled = self.goal_disabled[0];
        m.ai.targets.disabled = self.goal_disabled[1];
        m.ai.last_hurt_by_time = self.last_hurt_by_time;
        m.ai.last_hurt_by_ref = self.last_hurt_by_ref;
        if self.malus.len() == horizon_client::mobs::path::PATH_TYPES {
            for (dst, src) in m.ai.malus.iter_mut().zip(&self.malus) {
                *dst = src.map(f32::from_bits);
            }
        }
        if let Some(s) = self.steps {
            m.ai.steps.move_dist = f32::from_bits(s.floats_bits[0]);
            m.ai.steps.fly_dist = f32::from_bits(s.floats_bits[1]);
            m.ai.steps.next_step = f32::from_bits(s.floats_bits[2]);
            m.ai.steps.next_flap = f32::from_bits(s.floats_bits[3]);
            m.ai.steps.gallop = s.gallop;
        }
        if let Some(nav) = &self.nav {
            m.ai.nav.path = nav.path.as_ref().map(DiskPath::to_path);
            m.ai.pending_path = nav.pending_path.as_ref().map(DiskPath::to_path);
            m.ai.nav.target_pos = nav.target_pos;
            m.ai.nav.speed_modifier = f64::from_bits(nav.speed_modifier_bits);
            m.ai.nav.max_distance_to_waypoint = f32::from_bits(nav.max_distance_to_waypoint_bits);
            m.ai.nav.max_visited_multiplier = f32::from_bits(nav.max_visited_multiplier_bits);
            m.ai.nav.required_path_length = f32::from_bits(nav.required_path_length_bits);
            m.ai.nav.max_visited_nodes = nav.max_visited_nodes;
            m.ai.nav.stuck = nav.bools[0];
            m.ai.nav.can_float = nav.bools[1];
            m.ai.nav.can_open_doors = nav.bools[2];
            m.ai.nav.can_pass_doors = nav.bools[3];
            m.ai.nav.can_walk_over_fences = nav.bools[4];
            m.ai.nav.avoid_sun = nav.bools[5];
            m.ai.nav.below_surface = nav.bools[6];
        }
        if let Some(p) = &self.piglin {
            p.apply_scalar(&mut m.extra.piglin);
        }
        if let Some(r) = &self.raider {
            let dst = m.extra.raider.get_or_insert_with(Default::default);
            r.apply_to_state(dst);
        }
        if let Some(ext) = &self.ext {
            ext.apply_scalar(m, orig_id);
        }
    }

    pub fn apply_id_refs(&self, m: &mut Mob, map_id: &dyn Fn(u32) -> Option<u32>) {
        if let Some(target) = self.target {
            m.ai.target = target.to_who(map_id);
        }
        if let Some(hurt) = self.last_hurt_by {
            m.ai.last_hurt_by = hurt.to_who(map_id);
        }
        if !self.seen_cache.is_empty() {
            m.ai.seen_cache = self
                .seen_cache
                .iter()
                .filter_map(|&(w, b)| w.to_who(map_id).map(|mw| (mw, b)))
                .collect();
        }
        if !self.pushed.is_empty() {
            m.pushed = self.pushed.iter().copied().filter_map(map_id).collect();
        }
        if let Some(angry) = self.angry_at {
            m.extra.angry_at = angry.to_who(map_id);
        }
        if let Some(p) = &self.piglin {
            p.apply_ids(&mut m.extra.piglin, map_id);
        }
        if let Some(ext) = &self.ext {
            ext.apply_id_refs(m, map_id);
        }
    }
}

#[derive(Clone, Debug)]
pub struct DiskMobRuntime {
    pub age: u32,
    pub invulnerable: i32,
    pub last_hurt: f32,
    pub swell: i32,
    pub previous_swell: i32,
    pub ambient_timer: i32,
    pub rng_state: u64,
    pub rng_gaussian: Option<f64>,
    pub anger: i32,
    pub anger_end: i64,
    pub anger_stamp: Option<(i32, u32)>,
    pub counter: i32,
    pub counter2: i32,
    pub anim_ticks: i32,
    pub egg_time: i32,
    pub flag: bool,
    pub flag2: bool,
    pub vector: [f64; 3],
    pub ints: [i32; 6],
    pub body_adopted: bool,
    pub extra: Option<DiskMobExtra>,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskItemExtra {
    pub prev_bits: [u64; 3],
    pub vel_bits: [u64; 3],
    pub stuck_bits: [u64; 3],
    pub fall_distance_bits: u64,
    pub age: i32,
    pub pickup_delay: i64,
    pub flags: [bool; 6],
}

impl DiskItemExtra {
    pub fn from_item(d: &ItemEntity) -> Self {
        Self {
            prev_bits: [d.previous.x.to_bits(), d.previous.y.to_bits(), d.previous.z.to_bits()],
            vel_bits: [d.velocity.x.to_bits(), d.velocity.y.to_bits(), d.velocity.z.to_bits()],
            stuck_bits: [d.stuck.x.to_bits(), d.stuck.y.to_bits(), d.stuck.z.to_bits()],
            fall_distance_bits: d.fall_distance.to_bits(),
            age: d.age,
            pickup_delay: d.pickup_delay,
            flags: [
                d.on_ground,
                d.no_gravity,
                d.was_touching_water,
                d.vertical_collision,
                d.horizontal_collision,
                d.needs_sync,
            ],
        }
    }

    pub fn apply_to_item(&self, d: &mut ItemEntity) {
        d.previous = Vec3::new(
            f64::from_bits(self.prev_bits[0]),
            f64::from_bits(self.prev_bits[1]),
            f64::from_bits(self.prev_bits[2]),
        );
        d.velocity = Vec3::new(
            f64::from_bits(self.vel_bits[0]),
            f64::from_bits(self.vel_bits[1]),
            f64::from_bits(self.vel_bits[2]),
        );
        d.stuck = Vec3::new(
            f64::from_bits(self.stuck_bits[0]),
            f64::from_bits(self.stuck_bits[1]),
            f64::from_bits(self.stuck_bits[2]),
        );
        d.fall_distance = f64::from_bits(self.fall_distance_bits);
        d.age = self.age;
        d.pickup_delay = self.pickup_delay;
        d.on_ground = self.flags[0];
        d.no_gravity = self.flags[1];
        d.was_touching_water = self.flags[2];
        d.vertical_collision = self.flags[3];
        d.horizontal_collision = self.flags[4];
        d.needs_sync = self.flags[5];
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DiskItemRuntime {
    pub ticks: u32,
    pub bob_offset: f32,
    pub rng_state: u64,
    pub rng_gaussian: Option<f64>,
    pub extra: Option<DiskItemExtra>,
}
