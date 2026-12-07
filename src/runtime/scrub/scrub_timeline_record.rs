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


use super::scrub_timeline_types::*;
use super::scrub_timeline::*;

impl ScrubHistoryRing {
    pub fn record_tick(&mut self, game: &mut Game<'_>) {
        self.record_tick_inner(game, false);
    }

    pub fn record_initial_tick(&mut self, game: &mut Game<'_>) {
        if self.frames.is_empty() && with_state(|st| st.scrub_enabled) && !is_scrubbing() {
            self.record_tick_inner(game, true);
        }
    }

    fn record_tick_inner(&mut self, game: &mut Game<'_>, force_frozen: bool) {
        if !with_state(|st| st.scrub_enabled) {
            return;
        }
        self.sync_disk_client_world(game);
        if !force_frozen && !game.clock.runs_normally() {
            return;
        }
        let t_client_start = std::time::Instant::now();
        let m_cli_0 = StatmMem::current();
        let now = game.world.game_time;
        let current_epoch = get_rollback_epoch();
        let chunks_membership_rev = game.world.chunks.membership_revision();
        let mut force_extract = false;

        if let Some(back) = self.frames.back() {
            if now == back.game_time {
                if self.frames.len() >= 2
                    && back.dim == game.dim
                    && (game.world.revision != self.last_world_revision
                        || chunks_membership_rev != self.last_chunks_membership_rev)
                {
                    let (deltas, swaps, biome_deltas, light_deltas) =
                        self.extract_and_advance_chunk_deltas(game, chunks_membership_rev);
                    if !deltas.is_empty()
                        || !swaps.is_empty()
                        || !biome_deltas.is_empty()
                        || !light_deltas.is_empty()
                    {
                        self.merge_chunk_deltas_into_back(
                            game.world.shape.min_y,
                            deltas,
                            swaps,
                            biome_deltas,
                            light_deltas,
                        );
                    }
                }
                return;
            }
            if now < back.game_time {
                if current_epoch != self.last_rollback_epoch {
                    self.frames.retain(|f| f.game_time < now);
                    truncate_client_continuity_after(now - 1);
                    self.unsealed_inline_frames = self
                        .frames
                        .iter()
                        .filter(|f| matches!(f.particles, ParticleFrameRef::Inline(_)))
                        .count();
                    rrtl_truncate_client_after(now - 1);
                    scrub_disk_truncate_after(now - 1);
                    self.spilled_until_tick = self.spilled_until_tick.min(now - 1);
                    self.sync_disk_segs_if_changed();
                    self.checkpoint_markers.retain(|&t| t < now);
                    self.dim_markers.retain(|&(t, _)| t < now);
                    self.damage_markers.retain(|&t| t < now);
                    self.carried_sounds.clear();
                    self.reference_chunks = (&*game.world.chunks).clone();
                    self.last_world_revision = game.world.revision;
                    self.last_chunks_membership_rev = chunks_membership_rev;
                    self.last_dim = Some(game.dim);
                    self.last_rollback_epoch = current_epoch;
                } else {
                    self.rewind_reference_for_dropped_future(game.dim, now);
                    self.frames.retain(|f| f.game_time < now);
                    truncate_client_continuity_after(now - 1);
                    self.unsealed_inline_frames = self
                        .frames
                        .iter()
                        .filter(|f| matches!(f.particles, ParticleFrameRef::Inline(_)))
                        .count();
                    rrtl_truncate_client_after(now - 1);
                    scrub_disk_truncate_after(now - 1);
                    self.spilled_until_tick = self.spilled_until_tick.min(now - 1);
                    self.sync_disk_segs_if_changed();
                    self.checkpoint_markers.retain(|&t| t < now);
                    self.dim_markers.retain(|&(t, _)| t < now);
                    self.damage_markers.retain(|&t| t < now);
                    force_extract = true;
                }
                self.prune_dim_snapshots_to_frames(game.dim);
            }
        }

        if self.last_dim != Some(game.dim) {
            if let Some(prev_dim) = self.last_dim {
                self.dim_snapshots
                    .insert(prev_dim, self.reference_chunks.clone());
                if let Some(prev_t) = self
                    .frames
                    .iter()
                    .rev()
                    .find(|f| f.dim == prev_dim)
                    .map(|f| f.game_time)
                {
                    self.dim_snapshot_ticks.insert(prev_dim, prev_t);
                }
                self.dim_markers.push((now, game.dim));
            }
            self.reference_chunks = (&*game.world.chunks).clone();
            self.last_world_revision = game.world.revision;
            self.last_chunks_membership_rev = chunks_membership_rev;
            self.last_dim = Some(game.dim);
            self.last_rollback_epoch = current_epoch;
            force_extract = false;
        }
        if !self.dim_visuals.contains_key(&game.dim) && !game.rreturn_needs_dim_visual_sync(game.dim)
        {
            self.dim_visuals
                .insert(game.dim, game.rreturn_capture_dim_visual());
        }

        let t_deltas_0 = std::time::Instant::now();
        let (mut block_deltas, mut section_swaps, mut biome_deltas, mut light_deltas) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        if self.reference_chunks.is_empty() {
            self.sync_reference_chunks(game, chunks_membership_rev);
            self.last_rollback_epoch = current_epoch;
        } else if force_extract
            || game.world.revision != self.last_world_revision
            || chunks_membership_rev != self.last_chunks_membership_rev
        {
            let extracted = self.extract_and_advance_chunk_deltas(game, chunks_membership_rev);
            block_deltas = extracted.0;
            section_swaps = extracted.1;
            biome_deltas = extracted.2;
            light_deltas = extracted.3;
        }
        let t_deltas = t_deltas_0.elapsed();

        let t_entity_0 = std::time::Instant::now();
        self.entity_pool.observe(game, now);
        let t_entity_pool = t_entity_0.elapsed();

        let mut break_progress = Vec::new();
        for (&breaker, &(pos, stage, _)) in game.destroying.iter() {
            break_progress.push(BreakProgressRecord {
                breaker,
                pos,
                stage,
            });
        }

        let mut spawner_spins = Vec::new();
        for (&pos, be) in game.world.block_entities.iter() {
            if let BlockEntity::Spawner(s) = be {
                spawner_spins.push(SpawnerSpinRecord {
                    pos: [pos.0, pos.1, pos.2],
                    spin: s.spin,
                    o_spin: s.o_spin,
                    client_delay: s.client_delay,
                });
            }
        }

        let p_pos = game
            .player
            .as_ref()
            .map(|p| [p.position.x, p.position.y, p.position.z])
            .unwrap_or([0.0; 3]);
        let p_yaw = game.yaw;
        let p_pitch = game.pitch;

        let player_inventory = if let Some(prev) = &self.last_inventory
            && **prev == game.inventory
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(game.inventory.clone());
            self.last_inventory = Some(Arc::clone(&arc));
            arc
        };
        let player_armor = if let Some(prev) = &self.last_armor
            && **prev == game.armor
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(game.armor.clone());
            self.last_armor = Some(Arc::clone(&arc));
            arc
        };
        let player_offhand = if let Some(prev) = &self.last_offhand
            && **prev == game.offhand
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(game.offhand.clone());
            self.last_offhand = Some(Arc::clone(&arc));
            arc
        };
        let carried = if let Some(prev) = &self.last_carried
            && **prev == game.carried
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(game.carried.clone());
            self.last_carried = Some(Arc::clone(&arc));
            arc
        };
        let craft_grid = if let Some(prev) = &self.last_craft_grid
            && **prev == game.craft_grid
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(game.craft_grid.clone());
            self.last_craft_grid = Some(Arc::clone(&arc));
            arc
        };
        let ender_items = if let Some(prev) = &self.last_ender_items
            && **prev == game.ender_items
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(game.ender_items.clone());
            self.last_ender_items = Some(Arc::clone(&arc));
            arc
        };
        let (raw_visible_hands, hands_replaced) = game.rreturn_hand_visual_state();
        let visible_hands = if let Some(prev) = &self.last_visible_hands
            && **prev == raw_visible_hands
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(raw_visible_hands);
            self.last_visible_hands = Some(Arc::clone(&arc));
            arc
        };
        let cursor_pos = [game.cursor.0, game.cursor.1];
        let pointer_captured = game.rreturn_pointer_captured();
        let live_ui = capture_client_ui_snapshot(game);
        let ui = if let Some(prev) = &self.last_ui
            && **prev == live_ui
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(live_ui);
            self.last_ui = Some(Arc::clone(&arc));
            arc
        };
        let live_vfx = capture_client_visual_fx(game);
        let visual_fx = if let Some(prev) = &self.last_visual_fx
            && visual_fx_eq(prev, &live_vfx)
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(live_vfx);
            self.last_visual_fx = Some(Arc::clone(&arc));
            arc
        };
        let open_container_bes = if game.container.is_some() {
            let parts = game.container_parts();
            let mut vec = Vec::with_capacity(parts.len());
            for (pos, _) in parts {
                if let Some(be) = game.world.block_entities.get(&pos) {
                    vec.push((pos, be.clone()));
                }
            }
            if vec.is_empty() {
                self.last_open_bes = None;
                None
            } else if let Some(prev) = &self.last_open_bes
                && open_container_bes_equal(prev, &vec)
            {
                Some(Arc::clone(prev))
            } else {
                let arc = Arc::new(vec);
                self.last_open_bes = Some(Arc::clone(&arc));
                Some(arc)
            }
        } else {
            self.last_open_bes = None;
            None
        };
        let player_game_mode = game.mode_id();
        let player_previous_game_mode = game.previous_mode.map(|m| m.id());
        let player_experience = game.experience;
        let player_acting_abilities = game.acting_abilities;
        let player_abilities = game
            .player
            .as_ref()
            .map(|p| (p.invulnerable, p.may_fly, p.spectator, p.flying, p.flying_speed))
            .unwrap_or((false, false, false, false, 0.05));

        let fov_modifier = if game.view.fov_modifier > 0.05 {
            game.view.fov_modifier
        } else {
            1.0
        };
        let avatar_walk_dist = game.avatar.walk_dist;
        let avatar_bob = game.avatar.bob;
        let (
            player_sprinting,
            player_sneaking,
            player_fall_flying,
            player_hurt_time,
            player_hurt_dir,
            player_health,
            player_absorption,
            player_food,
            player_fire_ticks,
            player_air,
            player_ticks_frozen,
        ) = game
            .player
            .as_ref()
            .map(|p| {
                (
                    p.sprinting,
                    p.local_crouching,
                    p.fall_flying,
                    p.health.hurt_animation_time,
                    p.health.hurt_dir,
                    p.health.health(),
                    p.health.absorption(),
                    p.health.food.food,
                    p.fire_ticks,
                    p.air,
                    p.ticks_frozen,
                )
            })
            .unwrap_or((false, false, false, 0, 0.0, 20.0, 0.0, 20, 0, 300, 0));

        if player_hurt_time >= 9 && self.damage_markers.last().copied() != Some(now) {
            self.damage_markers.push(now);
        }

        let t_poses_0 = std::time::Instant::now();
        let mut mobs = Vec::with_capacity(game.mobs.len());
        for m in game.mobs.iter() {
            if m.removed {
                continue;
            }
            let template_idx = self
                .entity_pool
                .mob_latest
                .get(&m.id)
                .copied()
                .unwrap_or(0);
            mobs.push(MobPoseRecord {
                id: m.id,
                template_idx,
                pos: [m.position.x, m.position.y, m.position.z],
                yaw: m.yaw,
                body_yaw: m.body_yaw,
                head_yaw: m.head_yaw,
                head_pitch: m.head_pitch,
                limb_position: m.limb_position,
                limb_speed: m.limb_speed,
                attack_anim: m.anim.attack_anim,
                swell: m.swell as f32,
                health: m.health,
                alive: m.alive(),
                hurt_time: m.hurt_time,
                death_time: m.death_time,
                sheared: m.extra.sheared,
                color: m.extra.color,
                size: m.extra.size,
                profession: m.extra.profession.index().unwrap_or(0),
                villager_level: m.extra.villager_level,
                variant: m.extra.variant,
                variant2: m.extra.variant2,
                variant3: m.extra.variant3,
                age: m.extra.age,
                sitting: m.extra.sitting,
                sitting_pose: m.extra.sitting_pose,
                charged: m.extra.charged,
                invisible: m.invisible,
                glowing: m.glowing,
                fire_ticks: m.fire_ticks,
            });
        }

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

        let (is_swinging, swing_hand, swing_dur) = if let Some(c) = game.swing.current {
            (
                true,
                if c.hand == horizon_client::first_person::Hand::Off {
                    1
                } else {
                    0
                },
                c.duration_ticks,
            )
        } else {
            (false, 0, 0)
        };

        let arm_swing = ArmSwingRecord {
            swinging: is_swinging,
            hand: swing_hand,
            animation: game.swing.animation,
            old_animation: game.swing.old_animation,
            ticks: game.swing.ticks,
            duration: swing_dur,
            height_main: game.heights.main,
            height_off: game.heights.off,
        };
        let t_poses = t_poses_0.elapsed();

        let t_part_0 = std::time::Instant::now();
        if !self.pending_disk_particles.is_empty() && game.particles.live().next().is_some() {
            self.hydrate_pending_particles_if_needed(game);
        }
        let particle_states = self.track_live_particles(game);
        let live_particle_count = particle_states.len();
        let elder_guardians = game.particles.elder_guardians().to_vec();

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

        let max_ticks = scrub_max_history_ticks();
        if self.frames.len() >= max_ticks
            && self.frames.front().is_some_and(|f| f.game_time > self.spilled_until_tick)
        {
            let batch = RRTL_SEGMENT_TICKS.min((max_ticks / 2).max(60));
            let _ = self.spill_frames_batch(game, batch, true);
        }
        let mut evicted_any = false;
        while self.frames.len() >= max_ticks {
            if let Some(evicted) = self.frames.pop_front() {
                evicted_any = true;
                self.evictions_since_gc = self.evictions_since_gc.saturating_add(1);
                if matches!(evicted.particles, ParticleFrameRef::Inline(_)) {
                    self.unsealed_inline_frames = self.unsealed_inline_frames.saturating_sub(1);
                }
            }
        }
        if evicted_any && self.evictions_since_gc >= 120 {
            self.gc_entity_pool();
        }

        let b_tag = game.border.pack();
        let border = if self.last_border_tag.as_ref() == Some(&b_tag)
            && let Some(prev) = &self.last_border
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(game.border.clone());
            self.last_border_tag = Some(b_tag);
            self.last_border = Some(Arc::clone(&arc));
            arc
        };

        let boss_overlay = game.boss_overlay.clone();
        let saved_kinds = std::mem::take(&mut game.be_anims.kinds);
        let be_anims = if game.be_anims.chests.is_empty()
            && game.be_anims.books.is_empty()
            && game.be_anims.shulkers.is_empty()
            && game.be_anims.bells.is_empty()
            && game.be_anims.conduits.is_empty()
            && game.be_anims.skulls.is_empty()
            && game.be_anims.pots.is_empty()
            && game.be_anims.gateways.is_empty()
        {
            empty_client_be_anims()
        } else {
            Arc::new(game.be_anims.clone())
        };
        game.be_anims.kinds = saved_kinds;

        self.frames.push_back(TickHistoryFrame {
            game_time: now,
            dim: game.dim,
            day_time: game.world.day_time,
            weather: game.world.weather,
            border,
            boss_overlay,
            sculk_darkness: game.sculk.darkness,
            flash: game.flash,
            be_anims,
            spawner_spins,
            moving_pistons: game.world.moving_pistons.clone(),
            player_pos: p_pos,
            player_yaw: p_yaw,
            player_pitch: p_pitch,
            player_selected: game.selected,
            player_inventory,
            player_armor,
            player_offhand,
            player_using: game.using,
            player_use_duration: game.use_duration,
            player_health,
            player_absorption,
            player_food,
            player_fire_ticks,
            player_air,
            player_ticks_frozen,
            player_sneaking,
            player_fall_flying,
            player_game_mode,
            player_previous_game_mode,
            player_experience,
            player_acting_abilities,
            player_abilities,
            mobs: MobPoseFrameRef::Inline(mobs),
            items,
            orbs,
            tnts,
            falling,
            boats,
            carts,
            projectiles,
            tridents,
            rockets,
            crystals,
            paintings,
            item_frames,
            armor_stands,
            cushions,
            others,
            dragon,
            breath_clouds,
            fangs,
            thrown_potions,
            hook,
            block_deltas,
            section_swaps,
            biome_deltas,
            light_deltas,
            break_progress,
            arm_swing,
            particles: ParticleFrameRef::Inline(particle_states),
            elder_guardians,
            sounds,
            fov_modifier,
            avatar_walk_dist,
            avatar_bob,
            player_sprinting,
            player_hurt_time,
            player_hurt_dir,
            carried,
            inv_drag: game.inv_drag.clone(),
            craft_grid,
            ender_items,
            visible_hands,
            hands_replaced,
            cursor_pos,
            pointer_captured,
            ui,
            open_container_bes,
            visual_fx,
        });
        if let Some(first_t) = self.frames.front().map(|f| f.game_time) {
            trim_client_continuity_before(first_t);
            let keep_after = self.time_range().map(|(dmin, _)| dmin).unwrap_or(first_t);
            self.unloaded_chunks.retain(|_, (t, _)| *t >= keep_after);
        }
        capture_client_continuity_tick(game, now);
        self.unsealed_inline_frames += 1;
        self.maybe_seal_client_segment();
        let t_part = t_part_0.elapsed();
        let t_total = t_client_start.elapsed();
        let t_sub = t_deltas + t_entity_pool + t_poses + t_part;
        let t_misc = if t_total > t_sub { t_total - t_sub } else { std::time::Duration::ZERO };
        record_client_tick_perf(
            t_total.as_micros() as u64,
            t_deltas.as_micros() as u64,
            t_entity_pool.as_micros() as u64,
            t_poses.as_micros() as u64,
            t_part.as_micros() as u64,
            t_misc.as_micros() as u64,
        );
        let m_cli_1 = StatmMem::current();
        record_mem_client_tick(now, m_cli_0, m_cli_1, self.frames.len(), live_particle_count);
    }

}
