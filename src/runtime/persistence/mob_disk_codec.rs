use super::super::Mob;
use super::mob_disk_brains::*;
use super::mob_disk_extra::*;
use super::snapshots::{DiskPath, DiskWho};
use horizon_client::mobs::villager_brain;

impl DiskMobExtended {
    pub fn from_mob(m: &Mob) -> Option<Self> {
        let e = &m.extra;
        let pose_extra = (e.pose != 0
            || e.synced_pose != 0
            || e.pose_change_tick != 0
            || e.pose_epoch.is_some()
            || e.camel_sitting)
            .then_some(DiskMobPoseExtra {
                pose: e.pose,
                synced_pose: e.synced_pose,
                pose_change_tick: e.pose_change_tick,
                pose_epoch: e.pose_epoch,
                camel_sitting: e.camel_sitting,
            });
        let school = (e.leader.is_some() || e.lone || e.followers != 0).then_some(
            DiskSchoolExtra {
                leader: e.leader,
                lone: e.lone,
                followers: e.followers,
            },
        );
        let seat = e.seat.map(|(id, off, box_aabb)| {
            let min = box_aabb.min_position();
            let max = box_aabb.max_position();
            (
                id,
                off.to_bits(),
                [
                    min.x.to_bits(),
                    min.y.to_bits(),
                    min.z.to_bits(),
                    max.x.to_bits(),
                    max.y.to_bits(),
                    max.z.to_bits(),
                ],
            )
        });
        let vehicle_body = e
            .vehicle_body
            .map(|(id, a, b)| (id, a.to_bits(), b.to_bits()));
        let last_home_pos = (m.ai.home.is_none() && m.ai.home_position() != [0; 3])
            .then(|| m.ai.home_position());
        let armadillo = (e.armadillo.state != 0 || e.armadillo.in_state_ticks != 0)
            .then_some((e.armadillo.state, e.armadillo.in_state_ticks));
        let frog = (e.frog.tongue_target.is_some() || e.frog.discard_friction).then_some(
            DiskFrogExtra {
                tongue_target: e.frog.tongue_target,
                discard_friction: e.frog.discard_friction,
            },
        );
        let panda = e.panda.as_deref().map(|p| DiskPandaExtra {
            flags: p.flags,
            unhappy: p.unhappy,
            sneeze: p.sneeze,
            eat: p.eat,
            roll_counter: p.roll_counter,
            food_near: p.food_near,
            food_at_bits: p.food_at.map(|v| v.map(f64::to_bits)),
            held_count: p.held_count,
        });
        let illusions = e.illusions.as_ref().map(|il| DiskIllusionsExtra {
            ticks: il.ticks,
            offsets_bits: il.offsets.map(|arr| arr.map(|pt| pt.map(f64::to_bits))),
        });
        let allay = e.allay.as_deref().map(|a| DiskAllayExtra {
            pickup_cooldown: a.pickup_cooldown,
            noteblock: a.noteblock.map(|g| (g.dimension.to_owned(), g.pos)),
            liked_player_ttl: a.liked_player_ttl,
            jukebox: a.jukebox,
        });
        let warden_client_anger = e.warden.as_deref().map(|w| w.client_anger);
        let villager = e.villager.as_deref().map(|v| DiskVillagerExtra {
            raid: v.raid,
            raid_wave: v.raid_wave,
            last_traded_player: v.last_traded_player,
            last_gossip_time: v.last_gossip_time,
            last_gossip_decay: v.last_gossip_decay,
            food_level: v.food_level,
            last_slept: v.last_slept,
            sleeping_pos: v.sleeping_pos,
            golem_until: v.golem_until,
            data_finalized: v.data_finalized,
            lobotomized: v.lobotomized,
        });
        let rider_input = m.rider.map(|r| DiskEquineRider {
            strafe_bits: r.strafe.to_bits(),
            forward_bits: r.forward.to_bits(),
            yaw_bits: r.yaw.to_bits(),
            pitch_bits: r.pitch.to_bits(),
            jump_bits: r.jump.to_bits(),
            steer: r.steer,
            sprint: r.sprint,
            jumping: r.jumping,
            sneak: r.sneak,
            client: r.client,
        });
        let monster_brain = e
            .brain
            .as_deref()
            .map(DiskMonsterBrain::from_brain);
        let animal_brain = e
            .animal_brain
            .as_deref()
            .map(DiskAnimalBrain::from_brain);
        let villager_brain = e
            .villager
            .as_deref()
            .and_then(|v| v.brain.as_deref())
            .map(DiskVillagerBrain::from_brain);

        Some(Self {
            positions: e.positions.clone(),
            extra_prev_vel_bits: [
                e.previous_velocity.x.to_bits(),
                e.previous_velocity.y.to_bits(),
                e.previous_velocity.z.to_bits(),
            ],
            pose_extra,
            school,
            point_bits: e.point.map(|p| p.map(f64::to_bits)),
            repellent: e.repellent,
            opened_chest: e.opened_chest,
            scratch: e.scratch,
            last_stare_sound: e.last_stare_sound,
            relax_one: e.relax_one,
            on_sleeper: e.on_sleeper,
            trap: e.trap,
            trap_time: e.trap_time,
            stand_sliding: e.stand_sliding,
            nautilus_attack_cooldown_ttl: e.nautilus_attack_cooldown_ttl,
            static_env_stamp: e.static_env_stamp,
            max_swell: m.max_swell,
            fire_ticks: m.fire_ticks,
            ticks_frozen: m.ticks_frozen,
            frostbite_time: e.frostbite_time,
            frostbite_conversion: e.frostbite_conversion,
            air: m.air,
            persistent: m.persistent,
            standing_on: m.standing_on.clone(),
            gear_knockback_resistance_bits: m.gear_knockback_resistance.map(f64::to_bits),
            boarding_cooldown: e.boarding_cooldown,
            vehicle_order: e.vehicle_order,
            mount: e.mount,
            rider: e.rider,
            seat,
            vehicle_body,
            last_home_pos,
            memories: e
                .memories
                .iter()
                .map(|&(k, v, t)| (k.to_owned(), v, t))
                .collect(),
            armadillo,
            frog,
            goat_discard_friction: e.goat.discard_friction,
            panda,
            illusions,
            allay,
            warden_client_anger,
            villager,
            rider_input,
            monster_brain,
            animal_brain,
            villager_brain,
        })
    }

    pub fn apply_scalar(&self, m: &mut Mob, orig_id: u32) {
        m.max_swell = self.max_swell;
        m.fire_ticks = self.fire_ticks;
        m.ticks_frozen = self.ticks_frozen;
        m.extra.frostbite_time = self.frostbite_time;
        m.extra.frostbite_conversion = self.frostbite_conversion;
        m.air = self.air;
        m.persistent = self.persistent;
        m.standing_on = self.standing_on.clone();
        m.gear_knockback_resistance = self.gear_knockback_resistance_bits.map(f64::from_bits);
        m.rider = self.rider_input.map(|r| horizon_client::mobs::equine::Rider {
            strafe: f32::from_bits(r.strafe_bits),
            forward: f32::from_bits(r.forward_bits),
            yaw: f32::from_bits(r.yaw_bits),
            pitch: f32::from_bits(r.pitch_bits),
            jump: f32::from_bits(r.jump_bits),
            steer: r.steer,
            sprint: r.sprint,
            jumping: r.jumping,
            sneak: r.sneak,
            client: r.client,
        });
        if let Some(pos) = self.last_home_pos
            && m.ai.home.is_none()
        {
            m.ai.restore_home(pos, -1);
        }

        m.extra.positions = self.positions.clone();
        m.extra.previous_velocity = Vec3::new(
            f64::from_bits(self.extra_prev_vel_bits[0]),
            f64::from_bits(self.extra_prev_vel_bits[1]),
            f64::from_bits(self.extra_prev_vel_bits[2]),
        );
        if let Some(p) = &self.pose_extra {
            m.extra.pose = p.pose;
            m.extra.synced_pose = p.synced_pose;
            m.extra.pose_change_tick = p.pose_change_tick;
            m.extra.pose_epoch = p.pose_epoch;
            m.extra.camel_sitting = p.camel_sitting;
        }
        if let Some(s) = &self.school {
            m.extra.lone = s.lone;
            m.extra.followers = s.followers;
        }
        m.extra.point = self.point_bits.map(|b| b.map(f64::from_bits));
        m.extra.repellent = self.repellent;
        m.extra.opened_chest = self.opened_chest;
        m.extra.scratch = self.scratch;
        m.extra.last_stare_sound = self.last_stare_sound;
        m.extra.relax_one = self.relax_one;
        m.extra.on_sleeper = self.on_sleeper;
        m.extra.trap = self.trap;
        m.extra.trap_time = self.trap_time;
        m.extra.stand_sliding = self.stand_sliding;
        m.extra.nautilus_attack_cooldown_ttl = self.nautilus_attack_cooldown_ttl;
        m.extra.static_env_stamp = self.static_env_stamp;
        m.extra.boarding_cooldown = self.boarding_cooldown;
        m.extra.vehicle_order = self.vehicle_order;
        if !self.memories.is_empty() || !m.extra.memories.is_empty() {
            m.extra.memories.clear();
            for (k, v, t) in &self.memories {
                if let Some(static_k) = intern_extra_memory_key(k) {
                    m.extra.memories.push((static_k, *v, *t));
                }
            }
        }
        if let Some((st, ticks)) = self.armadillo {
            m.extra.armadillo.state = st;
            m.extra.armadillo.in_state_ticks = ticks;
        }
        if let Some(f) = &self.frog {
            m.extra.frog.discard_friction = f.discard_friction;
        }
        m.extra.goat.discard_friction = self.goat_discard_friction;
        if let Some(p) = &self.panda
            && let Some(dst) = m.extra.panda.as_deref_mut()
        {
            dst.flags = p.flags;
            dst.unhappy = p.unhappy;
            dst.sneeze = p.sneeze;
            dst.eat = p.eat;
            dst.roll_counter = p.roll_counter;
            dst.food_near = p.food_near;
            dst.food_at = p.food_at_bits.map(|v| v.map(f64::from_bits));
            dst.held_count = p.held_count;
        }
        if let Some(il) = &self.illusions
            && let Some(dst) = m.extra.illusions.as_mut()
        {
            dst.ticks = il.ticks;
            dst.offsets = il
                .offsets_bits
                .map(|arr| arr.map(|pt| pt.map(f64::from_bits)));
        }
        if let Some(al) = &self.allay {
            let dst = m.extra.allay.get_or_insert_with(Default::default);
            dst.pickup_cooldown = al.pickup_cooldown;
            dst.noteblock = al.noteblock.as_ref().map(|(dim, pos)| {
                horizon_client::mobs::allay::GlobalPos {
                    dimension: horizon_client::mobs::allay::dimension_id(dim),
                    pos: *pos,
                }
            });
            dst.liked_player_ttl = al.liked_player_ttl;
            dst.jukebox = al.jukebox;
        }
        if let Some(ca) = self.warden_client_anger
            && let Some(dst) = m.extra.warden.as_deref_mut()
        {
            dst.client_anger = ca;
        }
        if let Some(vil) = &self.villager {
            let dst = m.extra.villager.get_or_insert_with(Box::default);
            dst.raid = vil.raid;
            dst.raid_wave = vil.raid_wave;
            dst.last_traded_player = vil.last_traded_player;
            dst.last_gossip_time = vil.last_gossip_time;
            dst.last_gossip_decay = vil.last_gossip_decay;
            dst.food_level = vil.food_level;
            dst.last_slept = vil.last_slept;
            dst.sleeping_pos = vil.sleeping_pos;
            dst.golem_until = vil.golem_until;
            dst.data_finalized = vil.data_finalized;
            dst.lobotomized = vil.lobotomized;
        }
        if let Some(mb) = &self.monster_brain
            && horizon_client::mobs::monster_brain::has_brain(m.species())
        {
            if m.extra.brain.is_none() {
                let saved_rng = m.random.clone();
                horizon_client::mobs::monster_brain::init(m, i64::from(orig_id));
                m.random = saved_rng;
            }
            if let Some(dst) = m.extra.brain.as_deref_mut() {
                mb.apply_scalar(dst);
            }
        }
        if let Some(ab) = &self.animal_brain {
            if m.extra.animal_brain.is_none() {
                let saved_rng = m.random.clone();
                horizon_client::mobs::animal_brain::init(m, i64::from(orig_id));
                m.random = saved_rng;
            }
            if let Some(dst) = m.extra.animal_brain.as_deref_mut() {
                ab.apply_scalar(dst);
            }
        }
    }

    pub fn apply_id_refs(&self, m: &mut Mob, map_id: &dyn Fn(u32) -> Option<u32>) {
        if let Some(s) = &self.school {
            m.extra.leader = s.leader.and_then(map_id);
        }
        if let Some(id) = self.mount
            && let Some(nid) = map_id(id)
        {
            m.extra.mount = Some(nid);
        }
        if let Some(id) = self.rider
            && let Some(nid) = map_id(id)
        {
            m.extra.rider = Some(nid);
        }
        if let Some((id, off, b)) = self.seat
            && let Some(nid) = map_id(id)
        {
            m.extra.seat = Some((
                nid,
                f64::from_bits(off),
                horizon_core::geometry::Aabb::new(
                    Vec3::new(f64::from_bits(b[0]), f64::from_bits(b[1]), f64::from_bits(b[2])),
                    Vec3::new(f64::from_bits(b[3]), f64::from_bits(b[4]), f64::from_bits(b[5])),
                ),
            ));
        }
        if let Some((id, a, b)) = self.vehicle_body
            && let Some(nid) = map_id(id)
        {
            m.extra.vehicle_body = Some((nid, f32::from_bits(a), f32::from_bits(b)));
        }
        if let Some(f) = &self.frog {
            m.extra.frog.tongue_target = f.tongue_target.and_then(map_id);
        }
        if let Some(mb) = &self.monster_brain
            && let Some(dst) = m.extra.brain.as_deref_mut()
        {
            mb.apply_ids(dst, map_id);
        }
        if let Some(ab) = &self.animal_brain
            && let Some(dst) = m.extra.animal_brain.as_deref_mut()
        {
            ab.apply_ids(dst, map_id);
        }
    }

    pub fn apply_villager_brain(
        &self,
        m: &mut Mob,
        _orig_id: u32,
        game_time: i64,
        day_time: i64,
        map_id: &dyn Fn(u32) -> Option<u32>,
        vb: &DiskVillagerBrain,
    ) {
        let has_brain = m
            .extra
            .villager
            .as_deref()
            .is_some_and(|v| v.brain.is_some());
        if !has_brain {
            let saved_rng = m.random.clone();
            villager_brain::init(m, game_time, day_time, vb.shuffle_seed);
            m.random = saved_rng;
        }
        if let Some(dst) = m.extra.villager.as_deref_mut().and_then(|v| v.brain.as_deref_mut()) {
            vb.apply_scalar(dst);
            vb.apply_ids(dst, map_id);
        }
    }
}
