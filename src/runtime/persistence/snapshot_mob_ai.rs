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

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskBeeExtra {
    pub flags: u8,
    pub anger_end: i64,
    pub roll_bits: u32,
    pub roll_o_bits: u32,
    pub time_since_sting: i32,
    pub ticks_without_nectar: i32,
    pub stay_out_of_hive: i32,
    pub crops_grown: i32,
    pub hive_cooldown: i32,
    pub flower_cooldown: i32,
    pub flower: Option<[i32; 3]>,
    pub hive: Option<[i32; 3]>,
    pub under_water: i32,
    pub pollinating: bool,
    pub validate_hive_cooldown: i32,
    pub validate_flower_cooldown: i32,
    pub hive_blacklist: [[i32; 3]; 3],
    pub hive_blacklist_len: u8,
}

impl DiskBeeExtra {
    fn from_bee(b: &horizon_client::mobs::bee::Bee) -> Self {
        let mut bl = [[0; 3]; 3];
        let bl_len = b.hive_blacklist.len().min(3);
        bl[..bl_len].copy_from_slice(&b.hive_blacklist[..bl_len]);
        Self {
            flags: b.flags,
            anger_end: b.anger_end,
            roll_bits: b.roll.to_bits(),
            roll_o_bits: b.roll_o.to_bits(),
            time_since_sting: b.time_since_sting,
            ticks_without_nectar: b.ticks_without_nectar,
            stay_out_of_hive: b.stay_out_of_hive,
            crops_grown: b.crops_grown,
            hive_cooldown: b.hive_cooldown,
            flower_cooldown: b.flower_cooldown,
            flower: b.flower,
            hive: b.hive,
            under_water: b.under_water,
            pollinating: b.pollinating,
            validate_hive_cooldown: b.validate_hive_cooldown,
            validate_flower_cooldown: b.validate_flower_cooldown,
            hive_blacklist: bl,
            hive_blacklist_len: bl_len as u8,
        }
    }

    fn apply_to_bee(&self, b: &mut horizon_client::mobs::bee::Bee) {
        b.flags = self.flags;
        b.anger_end = self.anger_end;
        b.roll = f32::from_bits(self.roll_bits);
        b.roll_o = f32::from_bits(self.roll_o_bits);
        b.time_since_sting = self.time_since_sting;
        b.ticks_without_nectar = self.ticks_without_nectar;
        b.stay_out_of_hive = self.stay_out_of_hive;
        b.crops_grown = self.crops_grown;
        b.hive_cooldown = self.hive_cooldown;
        b.flower_cooldown = self.flower_cooldown;
        b.flower = self.flower;
        b.hive = self.hive;
        b.under_water = self.under_water;
        b.pollinating = self.pollinating;
        b.validate_hive_cooldown = self.validate_hive_cooldown;
        b.validate_flower_cooldown = self.validate_flower_cooldown;
        let len = usize::from(self.hive_blacklist_len).min(3);
        b.hive_blacklist = self.hive_blacklist[..len].to_vec();
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskMobControls {
    pub mov_wanted_bits: [u64; 3],
    pub mov_speed_bits: u64,
    pub mov_strafe_bits: [u32; 2],
    pub mov_op: u8,
    pub mov_kind: Option<DiskMoveKind>,
    pub look_wanted_bits: [u64; 3],
    pub look_rot_bits: [u32; 2],
    pub look_cooldown: i32,
    pub look_kind: Option<DiskLookKind>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiskWho {
    Player,
    Mob(u32),
}

impl DiskWho {
    pub fn from_who(w: horizon_client::mobs::Who) -> Self {
        match w {
            horizon_client::mobs::Who::Player => Self::Player,
            horizon_client::mobs::Who::Mob(id) => Self::Mob(id),
        }
    }

    pub fn to_who(self, map_id: &dyn Fn(u32) -> Option<u32>) -> Option<horizon_client::mobs::Who> {
        match self {
            Self::Player => Some(horizon_client::mobs::Who::Player),
            Self::Mob(id) => map_id(id).map(horizon_client::mobs::Who::Mob),
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskPath {
    pub nodes: Vec<[i32; 4]>,
    pub next: usize,
    pub target: [i32; 3],
    pub dist_to_target_bits: u32,
    pub reached: bool,
}

impl DiskPath {
    pub fn from_path(p: &horizon_client::mobs::path::Path) -> Self {
        Self {
            nodes: p
                .nodes
                .iter()
                .map(|n| [n.x, n.y, n.z, n.kind as usize as i32])
                .collect(),
            next: p.next,
            target: p.target,
            dist_to_target_bits: p.dist_to_target.to_bits(),
            reached: p.reached,
        }
    }

    pub fn to_path(&self) -> horizon_client::mobs::path::Path {
        horizon_client::mobs::path::Path {
            nodes: self
                .nodes
                .iter()
                .map(|n| horizon_client::mobs::path::PathNode {
                    x: n[0],
                    y: n[1],
                    z: n[2],
                    kind: horizon_client::mobs::path::PathType::ALL
                        .get(n[3].max(0) as usize)
                        .copied()
                        .unwrap_or(horizon_client::mobs::path::PathType::Blocked),
                })
                .collect(),
            next: self.next,
            target: self.target,
            dist_to_target: f32::from_bits(self.dist_to_target_bits),
            reached: self.reached,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskMobSteps {
    pub floats_bits: [u32; 4],
    pub gallop: i32,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskNavState {
    pub path: Option<DiskPath>,
    pub pending_path: Option<DiskPath>,
    pub target_pos: Option<[i32; 3]>,
    pub speed_modifier_bits: u64,
    pub max_distance_to_waypoint_bits: u32,
    pub max_visited_multiplier_bits: u32,
    pub required_path_length_bits: u32,
    pub max_visited_nodes: i32,
    pub bools: [bool; 7],
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskPiglinMemories {
    pub guarded_angry_at: Option<Option<[i32; 4]>>,
    pub cannot_hunt: bool,
    pub hurt: bool,
    pub baby_hoglin: Option<u32>,
    pub ride_wait: i32,
    pub activity: u8,
    pub hurt_seen: i32,
    pub piglins: i32,
    pub hoglins: i32,
    pub nearest_piglin: Option<u32>,
    pub adults: Vec<u32>,
    pub zombified: Option<DiskWho>,
    pub nemesis: Option<DiskWho>,
    pub sees_loved: bool,
    pub retreats: Vec<(DiskWho, [u64; 3])>,
    pub seen_admire: i32,
    pub reach_time: Option<i32>,
    pub walk_off: i32,
    pub admire_disabled: i32,
    pub ate_recently: i32,
    pub hit_stop: bool,
    pub spear_status: Option<u8>,
    pub spear_engage_time: Option<i32>,
    pub spear_charge_pos: Option<[u64; 3]>,
    pub spear_flee_time: Option<i32>,
    pub spear_flee_pos: Option<[u64; 3]>,
}

impl DiskPiglinMemories {
    fn from_memories(p: &horizon_client::mobs::piglin::Memories) -> Option<Self> {
        let act = match p.activity {
            horizon_client::mobs::piglin::Activity::Idle => 0,
            horizon_client::mobs::piglin::Activity::Fight => 1,
            horizon_client::mobs::piglin::Activity::Avoid => 2,
            horizon_client::mobs::piglin::Activity::Admire => 3,
            horizon_client::mobs::piglin::Activity::Celebrate => 4,
            horizon_client::mobs::piglin::Activity::Ride => 5,
        };
        let spear_status = p.spear.status.map(|s| match s {
            horizon_client::mobs::spear_use::SpearStatus::Approach => 0,
            horizon_client::mobs::spear_use::SpearStatus::Charging => 1,
            horizon_client::mobs::spear_use::SpearStatus::Retreat => 2,
        });
        let has_data = p.guarded_angry_at.is_some()
            || p.cannot_hunt
            || p.hurt
            || p.baby_hoglin.is_some()
            || p.ride_wait != 0
            || act != 0
            || p.hurt_seen != 0
            || p.piglins != 0
            || p.hoglins != 0
            || p.nearest_piglin.is_some()
            || !p.adults.is_empty()
            || p.zombified.is_some()
            || p.nemesis.is_some()
            || p.sees_loved
            || !p.retreats.is_empty()
            || p.seen_admire != 0
            || p.reach_time.is_some()
            || p.walk_off != 0
            || p.admire_disabled != 0
            || p.ate_recently != 0
            || p.hit_stop
            || spear_status.is_some()
            || p.spear.engage_time.is_some()
            || p.spear.charge_position.is_some()
            || p.spear.fleeing_time.is_some()
            || p.spear.fleeing_position.is_some();
        has_data.then(|| Self {
            guarded_angry_at: p.guarded_angry_at,
            cannot_hunt: p.cannot_hunt,
            hurt: p.hurt,
            baby_hoglin: p.baby_hoglin,
            ride_wait: p.ride_wait,
            activity: act,
            hurt_seen: p.hurt_seen,
            piglins: p.piglins,
            hoglins: p.hoglins,
            nearest_piglin: p.nearest_piglin,
            adults: p.adults.clone(),
            zombified: p.zombified.map(DiskWho::from_who),
            nemesis: p.nemesis.map(DiskWho::from_who),
            sees_loved: p.sees_loved,
            retreats: p
                .retreats
                .iter()
                .map(|(w, v)| (DiskWho::from_who(*w), [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()]))
                .collect(),
            seen_admire: p.seen_admire,
            reach_time: p.reach_time,
            walk_off: p.walk_off,
            admire_disabled: p.admire_disabled,
            ate_recently: p.ate_recently,
            hit_stop: p.hit_stop,
            spear_status,
            spear_engage_time: p.spear.engage_time,
            spear_charge_pos: p.spear.charge_position.map(|a| a.map(f64::to_bits)),
            spear_flee_time: p.spear.fleeing_time,
            spear_flee_pos: p.spear.fleeing_position.map(|a| a.map(f64::to_bits)),
        })
    }

    fn apply_scalar(&self, p: &mut horizon_client::mobs::piglin::Memories) {
        p.guarded_angry_at = self.guarded_angry_at;
        p.cannot_hunt = self.cannot_hunt;
        p.hurt = self.hurt;
        p.ride_wait = self.ride_wait;
        p.activity = match self.activity {
            1 => horizon_client::mobs::piglin::Activity::Fight,
            2 => horizon_client::mobs::piglin::Activity::Avoid,
            3 => horizon_client::mobs::piglin::Activity::Admire,
            4 => horizon_client::mobs::piglin::Activity::Celebrate,
            5 => horizon_client::mobs::piglin::Activity::Ride,
            _ => horizon_client::mobs::piglin::Activity::Idle,
        };
        p.hurt_seen = self.hurt_seen;
        p.piglins = self.piglins;
        p.hoglins = self.hoglins;
        p.sees_loved = self.sees_loved;
        p.seen_admire = self.seen_admire;
        p.reach_time = self.reach_time;
        p.walk_off = self.walk_off;
        p.admire_disabled = self.admire_disabled;
        p.ate_recently = self.ate_recently;
        p.hit_stop = self.hit_stop;
        p.spear.status = self.spear_status.map(|s| match s {
            1 => horizon_client::mobs::spear_use::SpearStatus::Charging,
            2 => horizon_client::mobs::spear_use::SpearStatus::Retreat,
            _ => horizon_client::mobs::spear_use::SpearStatus::Approach,
        });
        p.spear.engage_time = self.spear_engage_time;
        p.spear.charge_position = self.spear_charge_pos.map(|a| a.map(f64::from_bits));
        p.spear.fleeing_time = self.spear_flee_time;
        p.spear.fleeing_position = self.spear_flee_pos.map(|a| a.map(f64::from_bits));
    }

    fn apply_ids(
        &self,
        p: &mut horizon_client::mobs::piglin::Memories,
        map_id: &dyn Fn(u32) -> Option<u32>,
    ) {
        p.baby_hoglin = self.baby_hoglin.and_then(map_id);
        p.nearest_piglin = self.nearest_piglin.and_then(map_id);
        p.adults = self.adults.iter().copied().filter_map(map_id).collect();
        p.zombified = self.zombified.and_then(|w| w.to_who(map_id));
        p.nemesis = self.nemesis.and_then(|w| w.to_who(map_id));
        p.retreats = self
            .retreats
            .iter()
            .filter_map(|(w, v)| {
                w.to_who(map_id)
                    .map(|mw| (mw, Vec3::new(f64::from_bits(v[0]), f64::from_bits(v[1]), f64::from_bits(v[2]))))
            })
            .collect();
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskRaiderState {
    pub patrol_leader: bool,
    pub patrolling: bool,
    pub patrol_target: Option<[i32; 3]>,
    pub patrol_cooldown_until: i64,
    pub wave: i32,
    pub can_join_raid: bool,
    pub raid_id: Option<i32>,
    pub ticks_outside_raid: i32,
    pub celebrating: bool,
    pub active_raid: bool,
    pub raided: bool,
    pub raid_over: bool,
    pub raid_loss: bool,
    pub raid_center: [i32; 3],
    pub in_village: bool,
    pub banner_at_bits: Option<[u64; 3]>,
    pub banner_item: u32,
    pub unreachable_banners: Vec<(u32, i64)>,
    pub recruit_due: bool,
    pub homes: Option<Vec<[i32; 3]>>,
    pub rider: bool,
    pub registered: bool,
    pub hurt_seq: u64,
    pub pre_hurt_health_bits: u32,
}

impl DiskRaiderState {
    fn from_state(r: &horizon_client::mobs::raider::State) -> Self {
        Self {
            patrol_leader: r.patrol_leader,
            patrolling: r.patrolling,
            patrol_target: r.patrol_target,
            patrol_cooldown_until: r.patrol_cooldown_until,
            wave: r.wave,
            can_join_raid: r.can_join_raid,
            raid_id: r.raid_id,
            ticks_outside_raid: r.ticks_outside_raid,
            celebrating: r.celebrating,
            active_raid: r.active_raid,
            raided: r.raided,
            raid_over: r.raid_over,
            raid_loss: r.raid_loss,
            raid_center: r.raid_center,
            in_village: r.in_village,
            banner_at_bits: r.banner_at.map(|a| a.map(f64::to_bits)),
            banner_item: r.banner_item,
            unreachable_banners: r.unreachable_banners.clone(),
            recruit_due: r.recruit_due,
            homes: r.homes.as_deref().cloned(),
            rider: r.rider,
            registered: r.registered,
            hurt_seq: r.hurt_seq,
            pre_hurt_health_bits: r.pre_hurt_health.to_bits(),
        }
    }

    fn apply_to_state(&self, r: &mut horizon_client::mobs::raider::State) {
        r.patrol_leader = self.patrol_leader;
        r.patrolling = self.patrolling;
        r.patrol_target = self.patrol_target;
        r.patrol_cooldown_until = self.patrol_cooldown_until;
        r.wave = self.wave;
        r.can_join_raid = self.can_join_raid;
        r.raid_id = self.raid_id;
        r.ticks_outside_raid = self.ticks_outside_raid;
        r.celebrating = self.celebrating;
        r.active_raid = self.active_raid;
        r.raided = self.raided;
        r.raid_over = self.raid_over;
        r.raid_loss = self.raid_loss;
        r.raid_center = self.raid_center;
        r.in_village = self.in_village;
        r.banner_at = self.banner_at_bits.map(|a| a.map(f64::from_bits));
        r.banner_item = self.banner_item;
        r.unreachable_banners = self.unreachable_banners.clone();
        r.recruit_due = self.recruit_due;
        r.homes = self.homes.clone().map(std::sync::Arc::new);
        r.rider = self.rider;
        r.registered = self.registered;
        r.hurt_seq = self.hurt_seq;
        r.pre_hurt_health = f32::from_bits(self.pre_hurt_health_bits);
    }
}
