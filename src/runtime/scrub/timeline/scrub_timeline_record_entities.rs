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
use super::scrub_disk_types::{
    DiskClientContinuityTick, DiskClientFrame, DiskClientSegBlocks, DiskClientSegFull,
    DiskClientSegMeta, DiskClientTickBlocks, DiskParticleTemplate,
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


use super::super::fangs::Fangs;
use super::scrub_timeline_types::*;
use super::scrub_timeline::*;

pub fn cli_boss_overlay_eq(a: &BossOverlay, b: &BossOverlay) -> bool {
    if a.should_darken() != b.should_darken()
        || a.should_play_music() != b.should_play_music()
        || a.should_create_world_fog() != b.should_create_world_fog()
        || a.darken_amount(0.0).to_bits() != b.darken_amount(0.0).to_bits()
        || a.darken_amount(1.0).to_bits() != b.darken_amount(1.0).to_bits()
    {
        return false;
    }
    let now = horizon_client::boss_overlay::now_millis();
    let ab = a.bars(now);
    let bb = b.bars(now);
    ab.len() == bb.len()
        && ab.iter().zip(bb.iter()).all(|(x, y)| {
            x.progress.to_bits() == y.progress.to_bits()
                && x.color == y.color
                && x.overlay == y.overlay
                && x.name.plain() == y.name.plain()
        })
}

#[inline]
pub fn entity_pose_eq(a: &EntityPoseRecord, b: &EntityPoseRecord) -> bool {
    a.id == b.id
        && a.pos[0].to_bits() == b.pos[0].to_bits()
        && a.pos[1].to_bits() == b.pos[1].to_bits()
        && a.pos[2].to_bits() == b.pos[2].to_bits()
        && a.vel[0].to_bits() == b.vel[0].to_bits()
        && a.vel[1].to_bits() == b.vel[1].to_bits()
        && a.vel[2].to_bits() == b.vel[2].to_bits()
        && a.yaw.to_bits() == b.yaw.to_bits()
        && a.pitch.to_bits() == b.pitch.to_bits()
        && a.extra_i32 == b.extra_i32
        && a.extra_u16 == b.extra_u16
}

#[inline]
pub fn entity_poses_eq(a: &[EntityPoseRecord], b: &[EntityPoseRecord]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| entity_pose_eq(x, y))
}

pub fn tick_dyn_entities_eq(a: &TickDynEntities, b: &TickDynEntities) -> bool {
    (Arc::ptr_eq(&a.items, &b.items) || entity_poses_eq(&a.items, &b.items))
        && (Arc::ptr_eq(&a.boats, &b.boats) || entity_poses_eq(&a.boats, &b.boats))
        && (Arc::ptr_eq(&a.carts, &b.carts) || entity_poses_eq(&a.carts, &b.carts))
        && entity_poses_eq(&a.orbs, &b.orbs)
        && entity_poses_eq(&a.tnts, &b.tnts)
        && entity_poses_eq(&a.falling, &b.falling)
        && entity_poses_eq(&a.projectiles, &b.projectiles)
        && entity_poses_eq(&a.tridents, &b.tridents)
        && entity_poses_eq(&a.rockets, &b.rockets)
        && entity_poses_eq(&a.crystals, &b.crystals)
}

fn opt_player_abilities_eq(a: Option<PlayerAbilities>, b: Option<PlayerAbilities>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.invulnerable == y.invulnerable
                && x.flying == y.flying
                && x.may_fly == y.may_fly
                && x.instabuild == y.instabuild
                && x.may_build == y.may_build
                && x.flying_speed.to_bits() == y.flying_speed.to_bits()
                && x.walking_speed.to_bits() == y.walking_speed.to_bits()
        }
        _ => false,
    }
}

pub fn tick_frame_rare_eq(a: &TickFrameRare, b: &TickFrameRare) -> bool {
    a.weather.clear_time == b.weather.clear_time
        && a.weather.rain_time == b.weather.rain_time
        && a.weather.thunder_time == b.weather.thunder_time
        && a.weather.raining == b.weather.raining
        && a.weather.thundering == b.weather.thundering
        && a.weather.rain_level.0.to_bits() == b.weather.rain_level.0.to_bits()
        && a.weather.rain_level.1.to_bits() == b.weather.rain_level.1.to_bits()
        && a.weather.thunder_level.0.to_bits() == b.weather.thunder_level.0.to_bits()
        && a.weather.thunder_level.1.to_bits() == b.weather.thunder_level.1.to_bits()
        && Arc::ptr_eq(&a.border, &b.border)
        && Arc::ptr_eq(&a.boss_overlay, &b.boss_overlay)
        && a.sculk_darkness.0.to_bits() == b.sculk_darkness.0.to_bits()
        && a.sculk_darkness.1.to_bits() == b.sculk_darkness.1.to_bits()
        && a.flash == b.flash
        && Arc::ptr_eq(&a.be_anims, &b.be_anims)
        && a.player_selected == b.player_selected
        && Arc::ptr_eq(&a.player_inventory, &b.player_inventory)
        && Arc::ptr_eq(&a.player_armor, &b.player_armor)
        && Arc::ptr_eq(&a.player_offhand, &b.player_offhand)
        && a.player_using == b.player_using
        && a.player_use_duration == b.player_use_duration
        && a.player_health.to_bits() == b.player_health.to_bits()
        && a.player_absorption.to_bits() == b.player_absorption.to_bits()
        && a.player_food == b.player_food
        && a.player_fire_ticks == b.player_fire_ticks
        && a.player_air == b.player_air
        && a.player_ticks_frozen == b.player_ticks_frozen
        && a.player_sneaking == b.player_sneaking
        && a.player_fall_flying == b.player_fall_flying
        && a.player_sprinting == b.player_sprinting
        && a.player_hurt_time == b.player_hurt_time
        && a.player_hurt_dir.to_bits() == b.player_hurt_dir.to_bits()
        && a.player_game_mode == b.player_game_mode
        && a.player_previous_game_mode == b.player_previous_game_mode
        && a.player_experience.level == b.player_experience.level
        && a.player_experience.progress.to_bits() == b.player_experience.progress.to_bits()
        && a.player_experience.total == b.player_experience.total
        && a.player_experience.score == b.player_experience.score
        && opt_player_abilities_eq(a.player_acting_abilities, b.player_acting_abilities)
        && a.player_abilities.0 == b.player_abilities.0
        && a.player_abilities.1 == b.player_abilities.1
        && a.player_abilities.2 == b.player_abilities.2
        && a.player_abilities.3 == b.player_abilities.3
        && a.player_abilities.4.to_bits() == b.player_abilities.4.to_bits()
        && Arc::ptr_eq(&a.paintings, &b.paintings)
        && Arc::ptr_eq(&a.item_frames, &b.item_frames)
        && Arc::ptr_eq(&a.armor_stands, &b.armor_stands)
        && Arc::ptr_eq(&a.cushions, &b.cushions)
        && Arc::ptr_eq(&a.others, &b.others)
        && Arc::ptr_eq(&a.breath_clouds, &b.breath_clouds)
        && Arc::ptr_eq(&a.fangs, &b.fangs)
        && a.arm_swing.swinging == b.arm_swing.swinging
        && a.arm_swing.hand == b.arm_swing.hand
        && a.arm_swing.animation.to_bits() == b.arm_swing.animation.to_bits()
        && a.arm_swing.old_animation.to_bits() == b.arm_swing.old_animation.to_bits()
        && a.arm_swing.ticks == b.arm_swing.ticks
        && a.arm_swing.duration == b.arm_swing.duration
        && a.arm_swing.height_main.to_bits() == b.arm_swing.height_main.to_bits()
        && a.arm_swing.height_off.to_bits() == b.arm_swing.height_off.to_bits()
        && a.fov_modifier.to_bits() == b.fov_modifier.to_bits()
        && Arc::ptr_eq(&a.carried, &b.carried)
        && Arc::ptr_eq(&a.craft_grid, &b.craft_grid)
        && Arc::ptr_eq(&a.ender_items, &b.ender_items)
        && Arc::ptr_eq(&a.visible_hands, &b.visible_hands)
        && a.hands_replaced == b.hands_replaced
        && a.cursor_pos[0].to_bits() == b.cursor_pos[0].to_bits()
        && a.cursor_pos[1].to_bits() == b.cursor_pos[1].to_bits()
        && a.pointer_captured == b.pointer_captured
        && Arc::ptr_eq(&a.ui, &b.ui)
        && opt_arc_ptr_eq(&a.open_container_bes, &b.open_container_bes)
        && Arc::ptr_eq(&a.visual_fx, &b.visual_fx)
}

pub struct CapturedRingEntityPoses {
    pub dyn_entities: Option<Arc<TickDynEntities>>,
    pub paintings: Arc<Vec<Painting>>,
    pub item_frames: Arc<Vec<ItemFrame>>,
    pub armor_stands: Arc<Vec<ArmorStand>>,
    pub cushions: Arc<Vec<Cushion>>,
    pub others: Arc<Vec<OtherEntity>>,
    pub dragon: Option<DragonSnapshot>,
    pub breath_clouds: Arc<Vec<BreathSnapshot>>,
    pub fangs: Arc<Vec<Fangs>>,
    pub thrown_potions: Vec<(u32, [f64; 3], [f64; 3], u32)>,
    pub hook: Option<HookVisualRecord>,
}

impl ScrubHistoryRing {
    pub fn capture_ring_entity_poses(&mut self, game: &Game<'_>, now: i64) -> CapturedRingEntityPoses {
        let now_i32 = now as i32;
        let items = if game.dropped.is_empty() {
            if !self.last_items.is_empty() {
                self.last_items = empty_entity_poses();
            }
            empty_entity_poses()
        } else {
            let raw: Vec<EntityPoseRecord> = game
                .dropped
                .iter()
                .map(|d| EntityPoseRecord {
                    id: d.id,
                    pos: [d.position.x, d.position.y, d.position.z],
                    vel: [d.velocity.x, d.velocity.y, d.velocity.z],
                    yaw: 0.0,
                    pitch: 0.0,
                    extra_i32: (d.ticks as i32).wrapping_sub(now_i32),
                    extra_u16: d.stack.count.min(u16::MAX as u32) as u16,
                })
                .collect();
            if entity_poses_eq(&self.last_items, &raw) {
                Arc::clone(&self.last_items)
            } else {
                let arc: Arc<[EntityPoseRecord]> = Arc::from(raw);
                self.last_items = Arc::clone(&arc);
                arc
            }
        };

        let orbs: Vec<EntityPoseRecord> = game
            .orbs
            .iter()
            .map(|o| EntityPoseRecord {
                id: o.id,
                pos: [o.position.x, o.position.y, o.position.z],
                vel: [o.velocity.x, o.velocity.y, o.velocity.z],
                yaw: 0.0,
                pitch: 0.0,
                extra_i32: (o.ticks as i32).wrapping_sub(now_i32),
                extra_u16: o.value.clamp(0, u16::MAX as i32) as u16,
            })
            .collect();

        let tnts: Vec<EntityPoseRecord> = game
            .tnts
            .iter()
            .map(|t| EntityPoseRecord {
                id: t.id,
                pos: [t.position.x, t.position.y, t.position.z],
                vel: [t.velocity.x, t.velocity.y, t.velocity.z],
                yaw: t.rotation[0],
                pitch: t.rotation[1],
                extra_i32: t.fuse,
                extra_u16: 0,
            })
            .collect();

        let falling: Vec<EntityPoseRecord> = game
            .falling
            .iter()
            .map(|f| EntityPoseRecord {
                id: f.id,
                pos: [f.position.x, f.position.y, f.position.z],
                vel: [f.velocity.x, f.velocity.y, f.velocity.z],
                yaw: f.rotation[0],
                pitch: f.rotation[1],
                extra_i32: f.age,
                extra_u16: 0,
            })
            .collect();

        let boats = if game.boats.is_empty() {
            if !self.last_boats.is_empty() {
                self.last_boats = empty_entity_poses();
            }
            empty_entity_poses()
        } else {
            let raw: Vec<EntityPoseRecord> = game
                .boats
                .iter()
                .map(|b| EntityPoseRecord {
                    id: b.id,
                    pos: [b.position.x, b.position.y, b.position.z],
                    vel: [b.velocity.x, b.velocity.y, b.velocity.z],
                    yaw: b.yaw,
                    pitch: 0.0,
                    extra_i32: b.hurt_time,
                    extra_u16: 0,
                })
                .collect();
            if entity_poses_eq(&self.last_boats, &raw) {
                Arc::clone(&self.last_boats)
            } else {
                let arc: Arc<[EntityPoseRecord]> = Arc::from(raw);
                self.last_boats = Arc::clone(&arc);
                arc
            }
        };

        let carts = if game.carts.is_empty() {
            if !self.last_carts.is_empty() {
                self.last_carts = empty_entity_poses();
            }
            empty_entity_poses()
        } else {
            let raw: Vec<EntityPoseRecord> = game
                .carts
                .iter()
                .map(|c| EntityPoseRecord {
                    id: c.id,
                    pos: [c.position.x, c.position.y, c.position.z],
                    vel: [c.velocity.x, c.velocity.y, c.velocity.z],
                    yaw: c.yaw,
                    pitch: c.pitch,
                    extra_i32: c.hurt_time,
                    extra_u16: 0,
                })
                .collect();
            if entity_poses_eq(&self.last_carts, &raw) {
                Arc::clone(&self.last_carts)
            } else {
                let arc: Arc<[EntityPoseRecord]> = Arc::from(raw);
                self.last_carts = Arc::clone(&arc);
                arc
            }
        };

        let projectiles: Vec<EntityPoseRecord> = game
            .creatures
            .projectiles
            .iter()
            .map(|p| EntityPoseRecord {
                id: p.id,
                pos: [p.position.x, p.position.y, p.position.z],
                vel: [p.velocity.x, p.velocity.y, p.velocity.z],
                yaw: p.yaw,
                pitch: p.pitch,
                extra_i32: p.age as i32,
                extra_u16: 0,
            })
            .collect();

        let tridents: Vec<EntityPoseRecord> = game
            .tridents
            .iter()
            .map(|tr| EntityPoseRecord {
                id: tr.id,
                pos: [tr.position.x, tr.position.y, tr.position.z],
                vel: [tr.velocity.x, tr.velocity.y, tr.velocity.z],
                yaw: tr.yaw,
                pitch: tr.pitch,
                extra_i32: tr.in_ground_time.wrapping_sub(now_i32),
                extra_u16: 0,
            })
            .collect();

        let rockets: Vec<EntityPoseRecord> = game
            .rockets
            .iter()
            .map(|r| EntityPoseRecord {
                id: r.id,
                pos: [r.position.x, r.position.y, r.position.z],
                vel: [r.velocity.x, r.velocity.y, r.velocity.z],
                yaw: r.rotation[0],
                pitch: r.rotation[1],
                extra_i32: r.life,
                extra_u16: 0,
            })
            .collect();

        let crystals: Vec<EntityPoseRecord> = game
            .crystals
            .iter()
            .map(|c| EntityPoseRecord {
                id: c.id,
                pos: [c.position.x, c.position.y, c.position.z],
                vel: [0.0; 3],
                yaw: 0.0,
                pitch: 0.0,
                extra_i32: 0,
                extra_u16: 0,
            })
            .collect();

        let dyn_entities = if items.is_empty()
            && orbs.is_empty()
            && tnts.is_empty()
            && falling.is_empty()
            && boats.is_empty()
            && carts.is_empty()
            && projectiles.is_empty()
            && tridents.is_empty()
            && rockets.is_empty()
            && crystals.is_empty()
        {
            self.last_dyn_entities = None;
            None
        } else {
            let cand = TickDynEntities {
                items,
                orbs: orbs.into_boxed_slice(),
                tnts: tnts.into_boxed_slice(),
                falling: falling.into_boxed_slice(),
                boats,
                carts,
                projectiles: projectiles.into_boxed_slice(),
                tridents: tridents.into_boxed_slice(),
                rockets: rockets.into_boxed_slice(),
                crystals: crystals.into_boxed_slice(),
            };
            if let Some(prev) = &self.last_dyn_entities
                && tick_dyn_entities_eq(prev, &cand)
            {
                Some(Arc::clone(prev))
            } else {
                let arc = Arc::new(cand);
                self.last_dyn_entities = Some(Arc::clone(&arc));
                Some(arc)
            }
        };

        let p_stamp = game.paintings.stamp();
        let paintings = if self.last_paintings_stamp == Some(p_stamp) {
            Arc::clone(&self.last_paintings)
        } else {
            let arc = Arc::new(game.paintings.iter().cloned().collect());
            self.last_paintings_stamp = Some(p_stamp);
            self.last_paintings = Arc::clone(&arc);
            arc
        };

        let f_stamp = game.item_frames.stamp();
        let item_frames = if self.last_frames_stamp == Some(f_stamp) {
            Arc::clone(&self.last_item_frames)
        } else {
            let arc = Arc::new(game.item_frames.iter().cloned().collect());
            self.last_frames_stamp = Some(f_stamp);
            self.last_item_frames = Arc::clone(&arc);
            arc
        };

        let a_stamp = game.armor_stands.stamp();
        let armor_stands = if self.last_stands_stamp == Some(a_stamp) {
            Arc::clone(&self.last_armor_stands)
        } else {
            let arc = Arc::new(game.armor_stands.iter().cloned().collect());
            self.last_stands_stamp = Some(a_stamp);
            self.last_armor_stands = Arc::clone(&arc);
            arc
        };

        let c_stamp = game.cushions.stamp();
        let cushions = if self.last_cushions_stamp == Some(c_stamp) {
            Arc::clone(&self.last_cushions)
        } else {
            let arc = Arc::new(game.cushions.iter().cloned().collect());
            self.last_cushions_stamp = Some(c_stamp);
            self.last_cushions = Arc::clone(&arc);
            arc
        };

        let others = if game.others.is_empty() && self.last_others.is_empty() {
            Arc::clone(&self.last_others)
        } else {
            let arc = Arc::new(game.others.iter().cloned().collect());
            self.last_others = Arc::clone(&arc);
            arc
        };

        let dragon = game.dragon.as_ref().map(DragonSnapshot::from_live);

        let breath_clouds = if game.breath_clouds.is_empty() && self.last_breath.is_empty() {
            Arc::clone(&self.last_breath)
        } else {
            let v: Vec<BreathSnapshot> = game
                .breath_clouds
                .iter()
                .map(|c| {
                    let uuid = game.persist.uuids.get(&c.id).copied().unwrap_or([0; 4]);
                    let raw = game.persist.raw.get(&c.id);
                    BreathSnapshot {
                        id: c.id,
                        nbt: super::super::potions::potion_cloud_to_nbt(c, uuid, raw),
                        at: c.at,
                        motion: c.motion,
                        radius: c.radius,
                        age: c.age,
                        duration: c.duration,
                        from_dragon: c.from_dragon,
                        potion_none: c.potion.is_none(),
                        victims: c.victims.clone(),
                    }
                })
                .collect();
            let arc = Arc::new(v);
            self.last_breath = Arc::clone(&arc);
            arc
        };

        let fangs = if game.fangs.list.is_empty() && self.last_fangs.is_empty() {
            Arc::clone(&self.last_fangs)
        } else {
            let arc = Arc::new(game.fangs.list.iter().cloned().collect());
            self.last_fangs = Arc::clone(&arc);
            arc
        };

        let thrown_potions = game.potions.rreturn_thrown_poses();

        let hook = game.hook.as_ref().map(|h| {
            let (nibble, _, _, _, _, bobbing) = h.rreturn_fishing_state();
            HookVisualRecord {
                id: h.id(),
                pos: [h.position.x, h.position.y, h.position.z],
                vel: h.rreturn_velocity(),
                nibble,
                bobbing,
            }
        });

        CapturedRingEntityPoses {
            dyn_entities, paintings, item_frames, armor_stands, cushions,
            others, dragon, breath_clouds, fangs, thrown_potions, hook,
        }
    }

    pub fn capture_ring_audio_sounds(&mut self, game: &mut Game<'_>) -> Vec<SoundRecord> {
        game.audio.record_heard = true;
        let mut sounds = std::mem::take(&mut self.carried_sounds);
        let captured = std::mem::take(game.audio.capture.get_or_insert_with(Vec::new));
        for sound in captured {
            let norm = if sound.event.contains(':') {
                sound.event
            } else {
                format!("minecraft:{}", sound.event)
            };
            if norm.starts_with("minecraft:music.") {
                continue;
            }
            self.sound_rng_seq = self.sound_rng_seq.wrapping_add(1);
            let seed = (game.world.game_time as u64)
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(self.sound_rng_seq.wrapping_mul(1_442_695_040_888_963_407));
            let resolved = resolve_and_prewarm_sound(game, &norm, seed);
            let (sound_key, def_vol, def_pitch, atten_dist) = match resolved {
                Some((k, v, p, a)) => (Some(k), v, p, a),
                None => (None, 1.0, 1.0, 16),
            };
            if norm.starts_with("minecraft:music_disc.") {
                self.max_sound_lookback_ticks = self.max_sound_lookback_ticks.max(4800);
            }
            sounds.push(SoundRecord {
                identifier: norm,
                sound_key,
                position: sound.position,
                relative: false,
                volume: (sound.volume * def_vol).clamp(0.0, 4.0),
                pitch: (sound.pitch * def_pitch).clamp(0.5, 2.0),
                attenuation_distance: atten_dist,
                looping: false,
            });
        }
        let notifications = std::mem::take(&mut game.audio.engine.notifications);
        for notif in notifications {
            let norm = if notif.identifier.contains(':') {
                notif.identifier
            } else {
                format!("minecraft:{}", notif.identifier)
            };
            if norm.starts_with("minecraft:music.") {
                continue;
            }
            if !sounds.iter().any(|s| s.identifier == norm) {
                self.sound_rng_seq = self.sound_rng_seq.wrapping_add(1);
                let seed = (game.world.game_time as u64)
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(self.sound_rng_seq.wrapping_mul(1_442_695_040_888_963_407));
                let resolved = resolve_and_prewarm_sound(game, &norm, seed);
                let (sound_key, def_vol, def_pitch, atten_dist) = match resolved {
                    Some((k, v, p, a)) => (Some(k), v, p, a),
                    None => (None, 1.0, 1.0, 16),
                };
                if norm.starts_with("minecraft:music_disc.") {
                    self.max_sound_lookback_ticks = self.max_sound_lookback_ticks.max(4800);
                }
                sounds.push(SoundRecord {
                    identifier: norm,
                    sound_key,
                    position: notif.position,
                    relative: notif.relative,
                    volume: def_vol.clamp(0.0, 4.0),
                    pitch: def_pitch.clamp(0.5, 2.0),
                    attenuation_distance: atten_dist,
                    looping: notif.looping,
                });
            }
        }

        sounds
    }

    fn intern_particle_template(&mut self, p: &Particle) -> u32 {
        let g_bits = p.gravity.to_bits();
        let uv_bits = [
            p.uv[0].to_bits(),
            p.uv[1].to_bits(),
            p.uv[2].to_bits(),
            p.uv[3].to_bits(),
        ];
        for (idx, t) in self.particle_templates.iter().enumerate() {
            if t.ty == p.ty
                && t.lifetime == p.lifetime
                && t.gravity.to_bits() == g_bits
                && t.uv[0].to_bits() == uv_bits[0]
                && t.uv[1].to_bits() == uv_bits[1]
                && t.uv[2].to_bits() == uv_bits[2]
                && t.uv[3].to_bits() == uv_bits[3]
            {
                return idx as u32;
            }
        }
        let idx = self.particle_templates.len() as u32;
        self.particle_templates.push(p.clone());
        idx
    }

    pub fn track_live_particles(&mut self, game: &Game<'_>) -> Vec<ParticleTickState> {
        let mut prev_map: FxHashMap<
            (u64, u64, u64),
            VecDeque<(u32, u32, horizon_client::particles::ParticleType, i32)>,
        > = FxHashMap::default();
        for &(id, tpl_id, ty, lifetime, pos_bits) in &self.prev_particle_positions {
            prev_map
                .entry((pos_bits[0], pos_bits[1], pos_bits[2]))
                .or_default()
                .push_back((id, tpl_id, ty, lifetime));
        }

        let mut next_prev = Vec::new();
        let mut states = Vec::new();
        for p in game.particles.live() {
            let prev_key = (
                p.previous[0].to_bits(),
                p.previous[1].to_bits(),
                p.previous[2].to_bits(),
            );
            let mut matched = None;
            if let Some(bucket) = prev_map.get_mut(&prev_key)
                && let Some(pos) = bucket
                    .iter()
                    .position(|&(_, _, ty, lt)| ty == p.ty && lt == p.lifetime)
            {
                let (id, tpl_id, _, _) = bucket.remove(pos).unwrap();
                matched = Some((id, tpl_id));
            }
            let (id, template_id) = match matched {
                Some(existing) => existing,
                None => {
                    let id = self.next_particle_id;
                    self.next_particle_id = self.next_particle_id.wrapping_add(1).max(1);
                    let tpl_id = self.intern_particle_template(p);
                    (id, tpl_id)
                }
            };
            let cur_bits = [
                p.position[0].to_bits(),
                p.position[1].to_bits(),
                p.position[2].to_bits(),
            ];
            next_prev.push((id, template_id, p.ty, p.lifetime, cur_bits));
            states.push(ParticleTickState {
                id,
                template_id,
                pos: p.position,
                vel: p.velocity,
                size: p.size,
                rgba: p.rgba,
                age: p.age,
            });
        }
        self.prev_particle_positions = next_prev;
        states
    }
}
