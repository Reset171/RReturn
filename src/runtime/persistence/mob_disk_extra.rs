use super::super::Mob;
use super::snapshots::{DiskPath, DiskWho};
use horizon_core::geometry::Vec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiskLookKind {
    Default,
    SmoothSwimming(u32),
    Fixed,
    HappyGhast,
    Shulker,
}

impl DiskLookKind {
    pub fn from_look(k: horizon_client::mobs::control::LookKind) -> Self {
        match k {
            horizon_client::mobs::control::LookKind::Default => Self::Default,
            horizon_client::mobs::control::LookKind::SmoothSwimming(m) => {
                Self::SmoothSwimming(m.to_bits())
            }
            horizon_client::mobs::control::LookKind::Fixed => Self::Fixed,
            horizon_client::mobs::control::LookKind::HappyGhast => Self::HappyGhast,
            horizon_client::mobs::control::LookKind::Shulker => Self::Shulker,
        }
    }

    pub fn to_look(self) -> horizon_client::mobs::control::LookKind {
        match self {
            Self::Default => horizon_client::mobs::control::LookKind::Default,
            Self::SmoothSwimming(b) => {
                horizon_client::mobs::control::LookKind::SmoothSwimming(f32::from_bits(b))
            }
            Self::Fixed => horizon_client::mobs::control::LookKind::Fixed,
            Self::HappyGhast => horizon_client::mobs::control::LookKind::HappyGhast,
            Self::Shulker => horizon_client::mobs::control::LookKind::Shulker,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiskMoveKind {
    Ground,
    Flying { max_turn_bits: u32, hovers: bool },
    SmoothSwimming {
        max_turn_x_bits: u32,
        max_turn_y_bits: u32,
        in_water_bits: u32,
        outside_bits: u32,
        gravity: bool,
    },
    Custom,
}

impl DiskMoveKind {
    pub fn from_mov(k: horizon_client::mobs::control::MoveKind) -> Self {
        match k {
            horizon_client::mobs::control::MoveKind::Ground => Self::Ground,
            horizon_client::mobs::control::MoveKind::Flying { max_turn, hovers } => Self::Flying {
                max_turn_bits: max_turn.to_bits(),
                hovers,
            },
            horizon_client::mobs::control::MoveKind::SmoothSwimming {
                max_turn_x,
                max_turn_y,
                in_water,
                outside,
                gravity,
            } => Self::SmoothSwimming {
                max_turn_x_bits: max_turn_x.to_bits(),
                max_turn_y_bits: max_turn_y.to_bits(),
                in_water_bits: in_water.to_bits(),
                outside_bits: outside.to_bits(),
                gravity,
            },
            horizon_client::mobs::control::MoveKind::Custom => Self::Custom,
        }
    }

    pub fn to_mov(self) -> horizon_client::mobs::control::MoveKind {
        match self {
            Self::Ground => horizon_client::mobs::control::MoveKind::Ground,
            Self::Flying {
                max_turn_bits,
                hovers,
            } => horizon_client::mobs::control::MoveKind::Flying {
                max_turn: f32::from_bits(max_turn_bits),
                hovers,
            },
            Self::SmoothSwimming {
                max_turn_x_bits,
                max_turn_y_bits,
                in_water_bits,
                outside_bits,
                gravity,
            } => horizon_client::mobs::control::MoveKind::SmoothSwimming {
                max_turn_x: f32::from_bits(max_turn_x_bits),
                max_turn_y: f32::from_bits(max_turn_y_bits),
                in_water: f32::from_bits(in_water_bits),
                outside: f32::from_bits(outside_bits),
                gravity,
            },
            Self::Custom => horizon_client::mobs::control::MoveKind::Custom,
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskMobPoseExtra {
    pub pose: u8,
    pub synced_pose: u8,
    pub pose_change_tick: i64,
    pub pose_epoch: Option<i64>,
    pub camel_sitting: bool,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskSchoolExtra {
    pub leader: Option<u32>,
    pub lone: bool,
    pub followers: i32,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskFrogExtra {
    pub tongue_target: Option<u32>,
    pub discard_friction: bool,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskPandaExtra {
    pub flags: u8,
    pub unhappy: i32,
    pub sneeze: i32,
    pub eat: i32,
    pub roll_counter: i32,
    pub food_near: bool,
    pub food_at_bits: Option<[u64; 3]>,
    pub held_count: u32,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskIllusionsExtra {
    pub ticks: i32,
    pub offsets_bits: [[[u64; 3]; 4]; 2],
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskAllayExtra {
    pub pickup_cooldown: Option<i32>,
    pub noteblock: Option<(String, [i32; 3])>,
    pub liked_player_ttl: Option<i64>,
    pub jukebox: Option<[i32; 3]>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskVillagerExtra {
    pub raid: u8,
    pub raid_wave: bool,
    pub last_traded_player: Option<[i32; 4]>,
    pub last_gossip_time: i64,
    pub last_gossip_decay: i64,
    pub food_level: i32,
    pub last_slept: Option<i64>,
    pub sleeping_pos: Option<[i32; 3]>,
    pub golem_until: i64,
    pub data_finalized: bool,
    pub lobotomized: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskEquineRider {
    pub strafe_bits: u32,
    pub forward_bits: u32,
    pub yaw_bits: u32,
    pub pitch_bits: u32,
    pub jump_bits: u32,
    pub steer: bool,
    pub sprint: bool,
    pub jumping: bool,
    pub sneak: bool,
    pub client: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiskBrainSlot<T> {
    pub v: T,
    pub ttl: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiskVbTracker {
    Entity(DiskWho, bool),
    Block([i32; 3]),
    Point([u64; 3]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiskVbWalkTarget {
    pub target: DiskVbTracker,
    pub speed_bits: u32,
    pub close: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiskAbTracker {
    Entity {
        who: DiskWho,
        eye: bool,
        block_eye: bool,
    },
    Block([i32; 3]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiskAbWalkTarget {
    pub target: DiskAbTracker,
    pub speed_bits: u32,
    pub close: i32,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskMonsterBrain {
    pub activity: u8,
    pub attack_target: Option<DiskBrainSlot<DiskWho>>,
    pub attack_cooling_down: Option<DiskBrainSlot<bool>>,
    pub cant_reach_walk_target_since: Option<DiskBrainSlot<i64>>,
    pub hurt_by: Option<DiskBrainSlot<i64>>,
    pub hurt_by_entity: Option<DiskBrainSlot<DiskWho>>,
    pub look_target: Option<DiskBrainSlot<DiskVbTracker>>,
    pub mobs: Option<DiskBrainSlot<Vec<DiskWho>>>,
    pub nearest_attackable: Option<DiskBrainSlot<DiskWho>>,
    pub nearest_players: Option<DiskBrainSlot<Vec<DiskWho>>>,
    pub nearest_visible_player: Option<DiskBrainSlot<DiskWho>>,
    pub nearest_visible_targetable_player: Option<DiskBrainSlot<DiskWho>>,
    pub nearest_visible_targetable_players: Option<DiskBrainSlot<Vec<DiskWho>>>,
    pub path: Option<DiskBrainSlot<DiskPath>>,
    pub walk_target: Option<DiskBrainSlot<DiskVbWalkTarget>>,
    pub breeze_shoot: Option<i64>,
    pub breeze_shoot_charging: Option<i64>,
    pub breeze_shoot_recovering: Option<i64>,
    pub breeze_shoot_cooldown: Option<i64>,
    pub breeze_jump_cooldown: Option<i64>,
    pub breeze_jump_inhaling: Option<i64>,
    pub breeze_jump_target: Option<DiskBrainSlot<[i32; 3]>>,
    pub breeze_leaving_water: Option<i64>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskAnimalBrain {
    pub activity: u8,
    pub mobs: Option<DiskBrainSlot<Vec<DiskWho>>>,
    pub nearest_players: Option<DiskBrainSlot<Vec<DiskWho>>>,
    pub nearest_visible_player: Option<DiskBrainSlot<DiskWho>>,
    pub nearest_visible_targetable_player: Option<DiskBrainSlot<DiskWho>>,
    pub nearest_visible_targetable_players: Option<DiskBrainSlot<Vec<DiskWho>>>,
    pub nearest_visible_adult: Option<DiskBrainSlot<DiskWho>>,
    pub walk_target: Option<DiskBrainSlot<DiskAbWalkTarget>>,
    pub look_target: Option<DiskBrainSlot<DiskAbTracker>>,
    pub breed_target: Option<DiskBrainSlot<DiskWho>>,
    pub path: Option<DiskBrainSlot<DiskPath>>,
    pub hurt_by: Option<DiskBrainSlot<bool>>,
    pub hurt_by_entity: Option<DiskBrainSlot<DiskWho>>,
    pub cant_reach_walk_target_since: Option<DiskBrainSlot<i64>>,
    pub tempting_player: Option<DiskBrainSlot<DiskWho>>,
    pub temptation_cooldown_ticks: Option<DiskBrainSlot<i32>>,
    pub is_panicking: Option<DiskBrainSlot<bool>>,
    pub sniffer_digging: Option<DiskBrainSlot<bool>>,
    pub sniffer_sniffing_target: Option<DiskBrainSlot<[i32; 3]>>,
    pub sniffer_happy: Option<DiskBrainSlot<bool>>,
    pub sniff_cooldown: Option<i64>,
    pub gaze_cooldown_ticks: Option<DiskBrainSlot<i32>>,
    pub transport_items_cooldown_ticks: Option<DiskBrainSlot<i32>>,
    pub nearest_attackable: Option<DiskBrainSlot<DiskWho>>,
    pub attack_target: Option<DiskBrainSlot<DiskWho>>,
    pub attack_cooling_down: Option<DiskBrainSlot<bool>>,
    pub hunting_cooldown: Option<DiskBrainSlot<bool>>,
    pub play_dead_ticks: Option<DiskBrainSlot<i32>>,
    pub visited_block_positions: Option<DiskBrainSlot<Vec<[i32; 3]>>>,
    pub unreachable_transport_block_positions: Option<DiskBrainSlot<Vec<[i32; 3]>>>,
    pub doors_to_close: Option<DiskBrainSlot<Vec<[i32; 3]>>>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskVillagerBrain {
    pub shuffle_seed: i64,
    pub activity: u8,
    pub home: Option<DiskBrainSlot<[i32; 3]>>,
    pub job_site: Option<DiskBrainSlot<[i32; 3]>>,
    pub potential_job_site: Option<DiskBrainSlot<[i32; 3]>>,
    pub meeting_point: Option<DiskBrainSlot<[i32; 3]>>,
    pub secondary_job_site: Option<DiskBrainSlot<Vec<[i32; 3]>>>,
    pub mobs: Option<DiskBrainSlot<Vec<DiskWho>>>,
    pub visible_villager_babies: Option<DiskBrainSlot<Vec<DiskWho>>>,
    pub nearest_players: Option<DiskBrainSlot<Vec<DiskWho>>>,
    pub nearest_visible_player: Option<DiskBrainSlot<DiskWho>>,
    pub nearest_visible_targetable_player: Option<DiskBrainSlot<DiskWho>>,
    pub nearest_visible_targetable_players: Option<DiskBrainSlot<Vec<DiskWho>>>,
    pub walk_target: Option<DiskBrainSlot<DiskVbWalkTarget>>,
    pub look_target: Option<DiskBrainSlot<DiskVbTracker>>,
    pub interaction_target: Option<DiskBrainSlot<DiskWho>>,
    pub breed_target: Option<DiskBrainSlot<DiskWho>>,
    pub path: Option<DiskBrainSlot<DiskPath>>,
    pub doors_to_close: Option<DiskBrainSlot<Vec<[i32; 3]>>>,
    pub nearest_bed: Option<DiskBrainSlot<[i32; 3]>>,
    pub hurt_by: Option<DiskBrainSlot<i64>>,
    pub hurt_by_entity: Option<DiskBrainSlot<DiskWho>>,
    pub nearest_hostile: Option<DiskBrainSlot<DiskWho>>,
    pub hiding_place: Option<DiskBrainSlot<[i32; 3]>>,
    pub heard_bell_time: Option<DiskBrainSlot<i64>>,
    pub nearest_wanted_item: Option<DiskBrainSlot<[u64; 3]>>,
    pub cant_reach_walk_target_since: Option<DiskBrainSlot<i64>>,
    pub golem_detected_recently: Option<DiskBrainSlot<bool>>,
    pub last_slept: Option<DiskBrainSlot<i64>>,
    pub last_woken: Option<DiskBrainSlot<i64>>,
    pub last_worked_at_poi: Option<DiskBrainSlot<i64>>,
}

impl DiskVillagerBrain {
    fn from_brain(b: &horizon_client::mobs::villager_brain::Brain) -> Self {
        let m = &b.mem;
        Self {
            shuffle_seed: b.shuffle_seed,
            activity: match b.activity {
                villager_brain::Act::Core => 0,
                villager_brain::Act::Idle => 1,
                villager_brain::Act::Work => 2,
                villager_brain::Act::Play => 3,
                villager_brain::Act::Rest => 4,
                villager_brain::Act::Meet => 5,
                villager_brain::Act::Panic => 6,
                villager_brain::Act::Raid => 7,
                villager_brain::Act::PreRaid => 8,
                villager_brain::Act::Hide => 9,
            },
            home: vb_from(&m.home, |v| *v),
            job_site: vb_from(&m.job_site, |v| *v),
            potential_job_site: vb_from(&m.potential_job_site, |v| *v),
            meeting_point: vb_from(&m.meeting_point, |v| *v),
            secondary_job_site: vb_from(&m.secondary_job_site, Clone::clone),
            mobs: vb_from(&m.mobs, |v| v.iter().copied().map(DiskWho::from_who).collect()),
            visible_villager_babies: vb_from(&m.visible_villager_babies, |v| {
                v.iter().copied().map(DiskWho::from_who).collect()
            }),
            nearest_players: vb_from(&m.nearest_players, |v| {
                v.iter().copied().map(DiskWho::from_who).collect()
            }),
            nearest_visible_player: vb_from(&m.nearest_visible_player, |w| DiskWho::from_who(*w)),
            nearest_visible_targetable_player: vb_from(
                &m.nearest_visible_targetable_player,
                |w| DiskWho::from_who(*w),
            ),
            nearest_visible_targetable_players: vb_from(
                &m.nearest_visible_targetable_players,
                |v| v.iter().copied().map(DiskWho::from_who).collect(),
            ),
            walk_target: vb_from(&m.walk_target, |wt| DiskVbWalkTarget {
                target: vb_tracker_from(wt.target),
                speed_bits: wt.speed.to_bits(),
                close: wt.close,
            }),
            look_target: vb_from(&m.look_target, |t| vb_tracker_from(*t)),
            interaction_target: vb_from(&m.interaction_target, |w| DiskWho::from_who(*w)),
            breed_target: vb_from(&m.breed_target, |w| DiskWho::from_who(*w)),
            path: vb_from(&m.path, DiskPath::from_path),
            doors_to_close: vb_from(&m.doors_to_close, Clone::clone),
            nearest_bed: vb_from(&m.nearest_bed, |v| *v),
            hurt_by: vb_from(&m.hurt_by, |v| *v),
            hurt_by_entity: vb_from(&m.hurt_by_entity, |w| DiskWho::from_who(*w)),
            nearest_hostile: vb_from(&m.nearest_hostile, |w| DiskWho::from_who(*w)),
            hiding_place: vb_from(&m.hiding_place, |v| *v),
            heard_bell_time: vb_from(&m.heard_bell_time, |v| *v),
            nearest_wanted_item: vb_from(&m.nearest_wanted_item, |a| a.map(f64::to_bits)),
            cant_reach_walk_target_since: vb_from(&m.cant_reach_walk_target_since, |v| *v),
            golem_detected_recently: vb_from(&m.golem_detected_recently, |v| *v),
            last_slept: vb_from(&m.last_slept, |v| *v),
            last_woken: vb_from(&m.last_woken, |v| *v),
            last_worked_at_poi: vb_from(&m.last_worked_at_poi, |v| *v),
        }
    }

    fn apply_scalar(&self, b: &mut horizon_client::mobs::villager_brain::Brain) {
        b.activity = match self.activity {
            0 => villager_brain::Act::Core,
            2 => villager_brain::Act::Work,
            3 => villager_brain::Act::Play,
            4 => villager_brain::Act::Rest,
            5 => villager_brain::Act::Meet,
            6 => villager_brain::Act::Panic,
            7 => villager_brain::Act::Raid,
            8 => villager_brain::Act::PreRaid,
            9 => villager_brain::Act::Hide,
            _ => villager_brain::Act::Idle,
        };
        let m = &mut b.mem;
        vb_apply(&mut m.home, self.home.as_ref(), |v| Some(*v));
        vb_apply(&mut m.job_site, self.job_site.as_ref(), |v| Some(*v));
        vb_apply(&mut m.potential_job_site, self.potential_job_site.as_ref(), |v| Some(*v));
        vb_apply(&mut m.meeting_point, self.meeting_point.as_ref(), |v| Some(*v));
        vb_apply(&mut m.secondary_job_site, self.secondary_job_site.as_ref(), |v| {
            Some(v.clone())
        });
        vb_apply(&mut m.path, self.path.as_ref(), |p| Some(p.to_path()));
        vb_apply(&mut m.doors_to_close, self.doors_to_close.as_ref(), |v| {
            Some(v.clone())
        });
        vb_apply(&mut m.nearest_bed, self.nearest_bed.as_ref(), |v| Some(*v));
        vb_apply(&mut m.hurt_by, self.hurt_by.as_ref(), |v| Some(*v));
        vb_apply(&mut m.hiding_place, self.hiding_place.as_ref(), |v| Some(*v));
        vb_apply(&mut m.heard_bell_time, self.heard_bell_time.as_ref(), |v| Some(*v));
        vb_apply(&mut m.nearest_wanted_item, self.nearest_wanted_item.as_ref(), |a| {
            Some(a.map(f64::from_bits))
        });
        vb_apply(
            &mut m.cant_reach_walk_target_since,
            self.cant_reach_walk_target_since.as_ref(),
            |v| Some(*v),
        );
        vb_apply(
            &mut m.golem_detected_recently,
            self.golem_detected_recently.as_ref(),
            |v| Some(*v),
        );
        vb_apply(&mut m.last_slept, self.last_slept.as_ref(), |v| Some(*v));
        vb_apply(&mut m.last_woken, self.last_woken.as_ref(), |v| Some(*v));
        vb_apply(&mut m.last_worked_at_poi, self.last_worked_at_poi.as_ref(), |v| Some(*v));
    }

    fn apply_ids(
        &self,
        b: &mut horizon_client::mobs::villager_brain::Brain,
        map_id: &dyn Fn(u32) -> Option<u32>,
    ) {
        let m = &mut b.mem;
        vb_apply(&mut m.mobs, self.mobs.as_ref(), |l| {
            Some(l.iter().filter_map(|w| w.to_who(map_id)).collect())
        });
        vb_apply(
            &mut m.visible_villager_babies,
            self.visible_villager_babies.as_ref(),
            |l| Some(l.iter().filter_map(|w| w.to_who(map_id)).collect()),
        );
        vb_apply(&mut m.nearest_players, self.nearest_players.as_ref(), |l| {
            Some(l.iter().filter_map(|w| w.to_who(map_id)).collect())
        });
        vb_apply(
            &mut m.nearest_visible_player,
            self.nearest_visible_player.as_ref(),
            |w| w.to_who(map_id),
        );
        vb_apply(
            &mut m.nearest_visible_targetable_player,
            self.nearest_visible_targetable_player.as_ref(),
            |w| w.to_who(map_id),
        );
        vb_apply(
            &mut m.nearest_visible_targetable_players,
            self.nearest_visible_targetable_players.as_ref(),
            |l| Some(l.iter().filter_map(|w| w.to_who(map_id)).collect()),
        );
        vb_apply(&mut m.walk_target, self.walk_target.as_ref(), |wt| {
            vb_tracker_to(&wt.target, map_id).map(|target| {
                horizon_client::mobs::villager_brain::WalkTarget {
                    target,
                    speed: f32::from_bits(wt.speed_bits),
                    close: wt.close,
                }
            })
        });
        vb_apply(&mut m.look_target, self.look_target.as_ref(), |t| {
            vb_tracker_to(t, map_id)
        });
        vb_apply(
            &mut m.interaction_target,
            self.interaction_target.as_ref(),
            |w| w.to_who(map_id),
        );
        vb_apply(&mut m.breed_target, self.breed_target.as_ref(), |w| w.to_who(map_id));
        vb_apply(&mut m.hurt_by_entity, self.hurt_by_entity.as_ref(), |w| w.to_who(map_id));
        vb_apply(&mut m.nearest_hostile, self.nearest_hostile.as_ref(), |w| w.to_who(map_id));
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiskMobExtended {
    pub positions: Vec<[i32; 3]>,
    pub extra_prev_vel_bits: [u64; 3],
    pub pose_extra: Option<DiskMobPoseExtra>,
    pub school: Option<DiskSchoolExtra>,
    pub point_bits: Option<[u64; 3]>,
    pub repellent: Option<[i32; 3]>,
    pub opened_chest: Option<[i32; 3]>,
    pub scratch: [i32; 4],
    pub last_stare_sound: Option<u32>,
    pub relax_one: bool,
    pub on_sleeper: bool,
    pub trap: bool,
    pub trap_time: i32,
    pub stand_sliding: bool,
    pub nautilus_attack_cooldown_ttl: Option<i64>,
    pub static_env_stamp: Option<(u64, [u64; 3], [u32; 2])>,
    pub max_swell: i32,
    pub fire_ticks: i32,
    pub ticks_frozen: i32,
    pub frostbite_time: i32,
    pub frostbite_conversion: i32,
    pub air: i32,
    pub persistent: bool,
    pub standing_on: Option<String>,
    pub gear_knockback_resistance_bits: Option<u64>,
    pub boarding_cooldown: i32,
    pub vehicle_order: i64,
    pub mount: Option<u32>,
    pub rider: Option<u32>,
    pub seat: Option<(u32, u64, [u64; 6])>,
    pub vehicle_body: Option<(u32, u32, u32)>,
    pub last_home_pos: Option<[i32; 3]>,
    pub memories: Vec<(String, i64, i64)>,
    pub armadillo: Option<(u8, i32)>,
    pub frog: Option<DiskFrogExtra>,
    pub goat_discard_friction: bool,
    pub panda: Option<DiskPandaExtra>,
    pub illusions: Option<DiskIllusionsExtra>,
    pub allay: Option<DiskAllayExtra>,
    pub warden_client_anger: Option<i32>,
    pub villager: Option<DiskVillagerExtra>,
    pub rider_input: Option<DiskEquineRider>,
    pub monster_brain: Option<DiskMonsterBrain>,
    pub animal_brain: Option<DiskAnimalBrain>,
    #[serde(default)]
    pub villager_brain: Option<DiskVillagerBrain>,
}

