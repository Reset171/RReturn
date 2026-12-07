use super::mob_disk_extra::*;
use horizon_client::mobs::villager_brain;
use horizon_core::geometry::Vec3;

pub fn intern_extra_memory_key(key: &str) -> Option<&'static str> {
    match key {
        "long_jump_cooling_down" => Some("long_jump_cooling_down"),
        "ram_cooldown_ticks" => Some("ram_cooldown_ticks"),
        "is_pregnant" => Some("is_pregnant"),
        "hunted_recently" => Some("hunted_recently"),
        "attack_target_cooldown" => Some("attack_target_cooldown"),
        "home" => Some("home"),
        "dig_cooldown" => Some("dig_cooldown"),
        "is_emerging" => Some("is_emerging"),
        "minecraft:long_jump_cooling_down" => Some("minecraft:long_jump_cooling_down"),
        "minecraft:ram_cooldown_ticks" => Some("minecraft:ram_cooldown_ticks"),
        "minecraft:is_pregnant" => Some("minecraft:is_pregnant"),
        "minecraft:attack_target_cooldown" => Some("minecraft:attack_target_cooldown"),
        "minecraft:has_hunting_cooldown" => Some("minecraft:has_hunting_cooldown"),
        "minecraft:last_slept" => Some("minecraft:last_slept"),
        "minecraft:last_woken" => Some("minecraft:last_woken"),
        _ => None,
    }
}

pub fn vb_from<T, U>(
    slot: &horizon_client::mobs::villager_brain::Slot<T>,
    f: impl FnOnce(&T) -> U,
) -> Option<DiskBrainSlot<U>> {
    slot.get().map(|v| DiskBrainSlot {
        v: f(v),
        ttl: slot.ttl(),
    })
}

pub fn vb_apply<T, U>(
    slot: &mut horizon_client::mobs::villager_brain::Slot<T>,
    src: Option<&DiskBrainSlot<U>>,
    f: impl FnOnce(&U) -> Option<T>,
) {
    match src.and_then(|d| f(&d.v).map(|v| (v, d.ttl))) {
        Some((v, ttl)) => slot.set_ttl(v, ttl),
        None => slot.clear(),
    }
}

pub fn vb_unit_from(slot: &horizon_client::mobs::villager_brain::Slot<()>) -> Option<i64> {
    slot.present().then(|| slot.ttl())
}

pub fn vb_unit_apply(
    slot: &mut horizon_client::mobs::villager_brain::Slot<()>,
    src: Option<i64>,
) {
    match src {
        Some(ttl) => slot.set_ttl((), ttl),
        None => slot.clear(),
    }
}

pub fn ab_from<T, U>(
    slot: &horizon_client::mobs::animal_brain::Slot<T>,
    f: impl FnOnce(&T) -> U,
) -> Option<DiskBrainSlot<U>> {
    slot.get().map(|v| DiskBrainSlot {
        v: f(v),
        ttl: slot.ttl(),
    })
}

pub fn ab_apply<T, U>(
    slot: &mut horizon_client::mobs::animal_brain::Slot<T>,
    src: Option<&DiskBrainSlot<U>>,
    f: impl FnOnce(&U) -> Option<T>,
) {
    match src.and_then(|d| f(&d.v).map(|v| (v, d.ttl))) {
        Some((v, ttl)) => slot.set_ttl(v, ttl),
        None => slot.clear(),
    }
}

pub fn vb_tracker_from(t: horizon_client::mobs::villager_brain::Tracker) -> DiskVbTracker {
    match t {
        horizon_client::mobs::villager_brain::Tracker::Entity(w, eye) => {
            DiskVbTracker::Entity(DiskWho::from_who(w), eye)
        }
        horizon_client::mobs::villager_brain::Tracker::Block(p) => DiskVbTracker::Block(p),
        horizon_client::mobs::villager_brain::Tracker::Point(v) => {
            DiskVbTracker::Point(v.map(f64::to_bits))
        }
    }
}

pub fn vb_tracker_to(
    t: &DiskVbTracker,
    map_id: &dyn Fn(u32) -> Option<u32>,
) -> Option<horizon_client::mobs::villager_brain::Tracker> {
    match *t {
        DiskVbTracker::Entity(w, eye) => w
            .to_who(map_id)
            .map(|mw| horizon_client::mobs::villager_brain::Tracker::Entity(mw, eye)),
        DiskVbTracker::Block(p) => Some(horizon_client::mobs::villager_brain::Tracker::Block(p)),
        DiskVbTracker::Point(v) => Some(horizon_client::mobs::villager_brain::Tracker::Point(
            v.map(f64::from_bits),
        )),
    }
}

pub fn ab_tracker_from(t: horizon_client::mobs::animal_brain::Tracker) -> DiskAbTracker {
    match t {
        horizon_client::mobs::animal_brain::Tracker::Entity {
            who,
            eye,
            block_eye,
        } => DiskAbTracker::Entity {
            who: DiskWho::from_who(who),
            eye,
            block_eye,
        },
        horizon_client::mobs::animal_brain::Tracker::Block(p) => DiskAbTracker::Block(p),
    }
}

pub fn ab_tracker_to(
    t: &DiskAbTracker,
    map_id: &dyn Fn(u32) -> Option<u32>,
) -> Option<horizon_client::mobs::animal_brain::Tracker> {
    match *t {
        DiskAbTracker::Entity {
            who,
            eye,
            block_eye,
        } => who
            .to_who(map_id)
            .map(|mw| horizon_client::mobs::animal_brain::Tracker::Entity {
                who: mw,
                eye,
                block_eye,
            }),
        DiskAbTracker::Block(p) => Some(horizon_client::mobs::animal_brain::Tracker::Block(p)),
    }
}

impl DiskMonsterBrain {
    pub fn from_brain(b: &horizon_client::mobs::monster_brain::Brain) -> Self {
        let m = &b.mem;
        Self {
            activity: match b.activity {
                horizon_client::mobs::monster_brain::Act::Core => 0,
                horizon_client::mobs::monster_brain::Act::Idle => 1,
                horizon_client::mobs::monster_brain::Act::Fight => 2,
            },
            attack_target: vb_from(&m.attack_target, |w| DiskWho::from_who(*w)),
            attack_cooling_down: vb_from(&m.attack_cooling_down, |v| *v),
            cant_reach_walk_target_since: vb_from(&m.cant_reach_walk_target_since, |v| *v),
            hurt_by: vb_from(&m.hurt_by, |v| *v),
            hurt_by_entity: vb_from(&m.hurt_by_entity, |w| DiskWho::from_who(*w)),
            look_target: vb_from(&m.look_target, |t| vb_tracker_from(*t)),
            mobs: vb_from(&m.mobs, |list| {
                list.iter().copied().map(DiskWho::from_who).collect()
            }),
            nearest_attackable: vb_from(&m.nearest_attackable, |w| DiskWho::from_who(*w)),
            nearest_players: vb_from(&m.nearest_players, |list| {
                list.iter().copied().map(DiskWho::from_who).collect()
            }),
            nearest_visible_player: vb_from(&m.nearest_visible_player, |w| DiskWho::from_who(*w)),
            nearest_visible_targetable_player: vb_from(
                &m.nearest_visible_targetable_player,
                |w| DiskWho::from_who(*w),
            ),
            nearest_visible_targetable_players: vb_from(
                &m.nearest_visible_targetable_players,
                |list| list.iter().copied().map(DiskWho::from_who).collect(),
            ),
            path: vb_from(&m.path, DiskPath::from_path),
            walk_target: vb_from(&m.walk_target, |wt| DiskVbWalkTarget {
                target: vb_tracker_from(wt.target),
                speed_bits: wt.speed.to_bits(),
                close: wt.close,
            }),
            breeze_shoot: vb_unit_from(&m.breeze_shoot),
            breeze_shoot_charging: vb_unit_from(&m.breeze_shoot_charging),
            breeze_shoot_recovering: vb_unit_from(&m.breeze_shoot_recovering),
            breeze_shoot_cooldown: vb_unit_from(&m.breeze_shoot_cooldown),
            breeze_jump_cooldown: vb_unit_from(&m.breeze_jump_cooldown),
            breeze_jump_inhaling: vb_unit_from(&m.breeze_jump_inhaling),
            breeze_jump_target: vb_from(&m.breeze_jump_target, |v| *v),
            breeze_leaving_water: vb_unit_from(&m.breeze_leaving_water),
        }
    }

    pub fn apply_scalar(&self, b: &mut horizon_client::mobs::monster_brain::Brain) {
        b.activity = match self.activity {
            0 => horizon_client::mobs::monster_brain::Act::Core,
            2 => horizon_client::mobs::monster_brain::Act::Fight,
            _ => horizon_client::mobs::monster_brain::Act::Idle,
        };
        let m = &mut b.mem;
        vb_apply(&mut m.attack_cooling_down, self.attack_cooling_down.as_ref(), |v| Some(*v));
        vb_apply(
            &mut m.cant_reach_walk_target_since,
            self.cant_reach_walk_target_since.as_ref(),
            |v| Some(*v),
        );
        vb_apply(&mut m.hurt_by, self.hurt_by.as_ref(), |v| Some(*v));
        vb_apply(&mut m.path, self.path.as_ref(), |p| Some(p.to_path()));
        vb_unit_apply(&mut m.breeze_shoot, self.breeze_shoot);
        vb_unit_apply(&mut m.breeze_shoot_charging, self.breeze_shoot_charging);
        vb_unit_apply(&mut m.breeze_shoot_recovering, self.breeze_shoot_recovering);
        vb_unit_apply(&mut m.breeze_shoot_cooldown, self.breeze_shoot_cooldown);
        vb_unit_apply(&mut m.breeze_jump_cooldown, self.breeze_jump_cooldown);
        vb_unit_apply(&mut m.breeze_jump_inhaling, self.breeze_jump_inhaling);
        vb_apply(&mut m.breeze_jump_target, self.breeze_jump_target.as_ref(), |v| Some(*v));
        vb_unit_apply(&mut m.breeze_leaving_water, self.breeze_leaving_water);
    }

    pub fn apply_ids(
        &self,
        b: &mut horizon_client::mobs::monster_brain::Brain,
        map_id: &dyn Fn(u32) -> Option<u32>,
    ) {
        let m = &mut b.mem;
        vb_apply(&mut m.attack_target, self.attack_target.as_ref(), |w| w.to_who(map_id));
        vb_apply(&mut m.hurt_by_entity, self.hurt_by_entity.as_ref(), |w| w.to_who(map_id));
        vb_apply(&mut m.look_target, self.look_target.as_ref(), |t| vb_tracker_to(t, map_id));
        vb_apply(&mut m.mobs, self.mobs.as_ref(), |l| {
            Some(l.iter().filter_map(|w| w.to_who(map_id)).collect())
        });
        vb_apply(&mut m.nearest_attackable, self.nearest_attackable.as_ref(), |w| {
            w.to_who(map_id)
        });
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
    }
}

impl DiskAnimalBrain {
    pub fn from_brain(b: &horizon_client::mobs::animal_brain::Brain) -> Self {
        let m = &b.mem;
        Self {
            activity: match b.activity {
                horizon_client::mobs::animal_brain::Act::Core => 0,
                horizon_client::mobs::animal_brain::Act::Fight => 1,
                horizon_client::mobs::animal_brain::Act::PlayDead => 2,
                horizon_client::mobs::animal_brain::Act::Idle => 3,
                horizon_client::mobs::animal_brain::Act::Sniff => 4,
                horizon_client::mobs::animal_brain::Act::Dig => 5,
                horizon_client::mobs::animal_brain::Act::Panic => 6,
            },
            mobs: ab_from(&m.mobs, |l| l.iter().copied().map(DiskWho::from_who).collect()),
            nearest_players: ab_from(&m.nearest_players, |l| {
                l.iter().copied().map(DiskWho::from_who).collect()
            }),
            nearest_visible_player: ab_from(&m.nearest_visible_player, |w| DiskWho::from_who(*w)),
            nearest_visible_targetable_player: ab_from(
                &m.nearest_visible_targetable_player,
                |w| DiskWho::from_who(*w),
            ),
            nearest_visible_targetable_players: ab_from(
                &m.nearest_visible_targetable_players,
                |l| l.iter().copied().map(DiskWho::from_who).collect(),
            ),
            nearest_visible_adult: ab_from(&m.nearest_visible_adult, |w| DiskWho::from_who(*w)),
            walk_target: ab_from(&m.walk_target, |wt| DiskAbWalkTarget {
                target: ab_tracker_from(wt.target),
                speed_bits: wt.speed.to_bits(),
                close: wt.close,
            }),
            look_target: ab_from(&m.look_target, |t| ab_tracker_from(*t)),
            breed_target: ab_from(&m.breed_target, |w| DiskWho::from_who(*w)),
            path: ab_from(&m.path, DiskPath::from_path),
            hurt_by: ab_from(&m.hurt_by, |v| *v),
            hurt_by_entity: ab_from(&m.hurt_by_entity, |w| DiskWho::from_who(*w)),
            cant_reach_walk_target_since: ab_from(&m.cant_reach_walk_target_since, |v| *v),
            tempting_player: ab_from(&m.tempting_player, |w| DiskWho::from_who(*w)),
            temptation_cooldown_ticks: ab_from(&m.temptation_cooldown_ticks, |v| *v),
            is_panicking: ab_from(&m.is_panicking, |v| *v),
            sniffer_digging: ab_from(&m.sniffer_digging, |v| *v),
            sniffer_sniffing_target: ab_from(&m.sniffer_sniffing_target, |v| *v),
            sniffer_happy: ab_from(&m.sniffer_happy, |v| *v),
            sniff_cooldown: m.sniff_cooldown.present().then(|| m.sniff_cooldown.ttl()),
            gaze_cooldown_ticks: ab_from(&m.gaze_cooldown_ticks, |v| *v),
            transport_items_cooldown_ticks: ab_from(&m.transport_items_cooldown_ticks, |v| *v),
            nearest_attackable: ab_from(&m.nearest_attackable, |w| DiskWho::from_who(*w)),
            attack_target: ab_from(&m.attack_target, |w| DiskWho::from_who(*w)),
            attack_cooling_down: ab_from(&m.attack_cooling_down, |v| *v),
            hunting_cooldown: ab_from(&m.hunting_cooldown, |v| *v),
            play_dead_ticks: ab_from(&m.play_dead_ticks, |v| *v),
            visited_block_positions: ab_from(&m.visited_block_positions, Clone::clone),
            unreachable_transport_block_positions: ab_from(
                &m.unreachable_transport_block_positions,
                Clone::clone,
            ),
            doors_to_close: ab_from(&m.doors_to_close, Clone::clone),
        }
    }

    pub fn apply_scalar(&self, b: &mut horizon_client::mobs::animal_brain::Brain) {
        b.activity = match self.activity {
            0 => horizon_client::mobs::animal_brain::Act::Core,
            1 => horizon_client::mobs::animal_brain::Act::Fight,
            2 => horizon_client::mobs::animal_brain::Act::PlayDead,
            4 => horizon_client::mobs::animal_brain::Act::Sniff,
            5 => horizon_client::mobs::animal_brain::Act::Dig,
            6 => horizon_client::mobs::animal_brain::Act::Panic,
            _ => horizon_client::mobs::animal_brain::Act::Idle,
        };
        let m = &mut b.mem;
        ab_apply(&mut m.path, self.path.as_ref(), |p| Some(p.to_path()));
        ab_apply(&mut m.hurt_by, self.hurt_by.as_ref(), |v| Some(*v));
        ab_apply(
            &mut m.cant_reach_walk_target_since,
            self.cant_reach_walk_target_since.as_ref(),
            |v| Some(*v),
        );
        ab_apply(
            &mut m.temptation_cooldown_ticks,
            self.temptation_cooldown_ticks.as_ref(),
            |v| Some(*v),
        );
        ab_apply(&mut m.is_panicking, self.is_panicking.as_ref(), |v| Some(*v));
        ab_apply(&mut m.sniffer_digging, self.sniffer_digging.as_ref(), |v| Some(*v));
        ab_apply(
            &mut m.sniffer_sniffing_target,
            self.sniffer_sniffing_target.as_ref(),
            |v| Some(*v),
        );
        ab_apply(&mut m.sniffer_happy, self.sniffer_happy.as_ref(), |v| Some(*v));
        match self.sniff_cooldown {
            Some(ttl) => m.sniff_cooldown.set_ttl((), ttl),
            None => m.sniff_cooldown.clear(),
        }
        ab_apply(&mut m.gaze_cooldown_ticks, self.gaze_cooldown_ticks.as_ref(), |v| Some(*v));
        ab_apply(
            &mut m.transport_items_cooldown_ticks,
            self.transport_items_cooldown_ticks.as_ref(),
            |v| Some(*v),
        );
        ab_apply(
            &mut m.attack_cooling_down,
            self.attack_cooling_down.as_ref(),
            |v| Some(*v),
        );
        ab_apply(&mut m.hunting_cooldown, self.hunting_cooldown.as_ref(), |v| Some(*v));
        ab_apply(&mut m.play_dead_ticks, self.play_dead_ticks.as_ref(), |v| Some(*v));
        ab_apply(
            &mut m.visited_block_positions,
            self.visited_block_positions.as_ref(),
            |v| Some(v.clone()),
        );
        ab_apply(
            &mut m.unreachable_transport_block_positions,
            self.unreachable_transport_block_positions.as_ref(),
            |v| Some(v.clone()),
        );
        ab_apply(&mut m.doors_to_close, self.doors_to_close.as_ref(), |v| Some(v.clone()));
    }

    pub fn apply_ids(
        &self,
        b: &mut horizon_client::mobs::animal_brain::Brain,
        map_id: &dyn Fn(u32) -> Option<u32>,
    ) {
        let m = &mut b.mem;
        ab_apply(&mut m.mobs, self.mobs.as_ref(), |l| {
            Some(l.iter().filter_map(|w| w.to_who(map_id)).collect())
        });
        ab_apply(&mut m.nearest_players, self.nearest_players.as_ref(), |l| {
            Some(l.iter().filter_map(|w| w.to_who(map_id)).collect())
        });
        ab_apply(
            &mut m.nearest_visible_player,
            self.nearest_visible_player.as_ref(),
            |w| w.to_who(map_id),
        );
        ab_apply(
            &mut m.nearest_visible_targetable_player,
            self.nearest_visible_targetable_player.as_ref(),
            |w| w.to_who(map_id),
        );
        ab_apply(
            &mut m.nearest_visible_targetable_players,
            self.nearest_visible_targetable_players.as_ref(),
            |l| Some(l.iter().filter_map(|w| w.to_who(map_id)).collect()),
        );
        ab_apply(
            &mut m.nearest_visible_adult,
            self.nearest_visible_adult.as_ref(),
            |w| w.to_who(map_id),
        );
        ab_apply(&mut m.walk_target, self.walk_target.as_ref(), |wt| {
            ab_tracker_to(&wt.target, map_id).map(|target| {
                horizon_client::mobs::animal_brain::WalkTarget {
                    target,
                    speed: f32::from_bits(wt.speed_bits),
                    close: wt.close,
                }
            })
        });
        ab_apply(&mut m.look_target, self.look_target.as_ref(), |t| ab_tracker_to(t, map_id));
        ab_apply(&mut m.breed_target, self.breed_target.as_ref(), |w| w.to_who(map_id));
        ab_apply(&mut m.hurt_by_entity, self.hurt_by_entity.as_ref(), |w| w.to_who(map_id));
        ab_apply(&mut m.tempting_player, self.tempting_player.as_ref(), |w| w.to_who(map_id));
        ab_apply(&mut m.nearest_attackable, self.nearest_attackable.as_ref(), |w| {
            w.to_who(map_id)
        });
        ab_apply(&mut m.attack_target, self.attack_target.as_ref(), |w| w.to_who(map_id));
    }
}

