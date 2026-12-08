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

pub struct CapturedRingEntityPoses {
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
    pub fangs: Arc<Vec<Fangs>>,
    pub thrown_potions: Vec<(u32, [f64; 3], [f64; 3], u32)>,
    pub hook: Option<HookVisualRecord>,
}

impl ScrubHistoryRing {
    pub fn capture_ring_entity_poses(&mut self, game: &Game<'_>) -> CapturedRingEntityPoses {
        let items = game
            .dropped
            .iter()
            .map(|d| EntityPoseRecord {
                id: d.id,
                pos: [d.position.x, d.position.y, d.position.z],
                vel: [d.velocity.x, d.velocity.y, d.velocity.z],
                yaw: 0.0,
                pitch: 0.0,
                extra_i32: d.ticks as i32,
                extra_u16: d.stack.count.min(u16::MAX as u32) as u16,
            })
            .collect();

        let orbs = game
            .orbs
            .iter()
            .map(|o| EntityPoseRecord {
                id: o.id,
                pos: [o.position.x, o.position.y, o.position.z],
                vel: [o.velocity.x, o.velocity.y, o.velocity.z],
                yaw: 0.0,
                pitch: 0.0,
                extra_i32: o.ticks as i32,
                extra_u16: o.value.clamp(0, u16::MAX as i32) as u16,
            })
            .collect();

        let tnts = game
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

        let falling = game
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

        let boats = game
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

        let carts = game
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

        let projectiles = game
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

        let tridents = game
            .tridents
            .iter()
            .map(|tr| EntityPoseRecord {
                id: tr.id,
                pos: [tr.position.x, tr.position.y, tr.position.z],
                vel: [tr.velocity.x, tr.velocity.y, tr.velocity.z],
                yaw: tr.yaw,
                pitch: tr.pitch,
                extra_i32: tr.in_ground_time,
                extra_u16: 0,
            })
            .collect();

        let rockets = game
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

        let crystals = game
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
            items, orbs, tnts, falling, boats, carts, projectiles, tridents,
            rockets, crystals, paintings, item_frames, armor_stands, cushions,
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
