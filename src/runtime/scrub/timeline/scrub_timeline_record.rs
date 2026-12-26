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

use super::scrub_timeline_record_entities::*;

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
        if !force_frozen && !game.clock.runs_normally() && !self.frames.is_empty() {
            return;
        }
        let t_client_start = std::time::Instant::now();
        let m_cli_0 = StatmMem::current();
        let now = game.world.game_time;
        let current_epoch = get_rollback_epoch();
        let chunks_membership_rev = game.world.chunks.membership_revision();
        let chunks_touch_cursor = game.world.chunks.touch_cursor();
        let mut force_extract = false;

        if let Some(back) = self.frames.back() {
            if now == back.game_time {
                if self.frames.len() >= 2
                    && back.dim == game.dim
                    && (game.world.revision != self.last_world_revision
                        || chunks_membership_rev != self.last_chunks_membership_rev
                        || chunks_touch_cursor != self.last_chunks_touch_cursor)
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
                    self.prune_sealed_world_deltas();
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
                    self.last_chunks_touch_cursor = chunks_touch_cursor;
                    self.last_dim = Some(game.dim);
                    self.last_rollback_epoch = current_epoch;
                } else {
                    self.rewind_reference_for_dropped_future(game.dim, now);
                    self.frames.retain(|f| f.game_time < now);
                    self.prune_sealed_world_deltas();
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

        if self.dim_markers.last().copied() != Some((now, game.dim)) {
            // Track dim change marker and mark pools dirty.
        }
        if self.last_dim != Some(game.dim) {
            if let Some(prev_dim) = self.last_dim {
                self.pending_disk_dim_snapshots.remove(&prev_dim);
                self.dim_snapshots
                    .insert(prev_dim, self.reference_chunks.clone());
                self.pools_dirty = true;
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
                self.pools_dirty = true;
            }
            self.reference_chunks = (&*game.world.chunks).clone();
            self.last_world_revision = game.world.revision;
            self.last_chunks_membership_rev = chunks_membership_rev;
            self.last_chunks_touch_cursor = chunks_touch_cursor;
            self.last_dim = Some(game.dim);
            self.last_rollback_epoch = current_epoch;
            force_extract = false;
        }
        if !self.dim_visuals.contains_key(&game.dim) && !game.rreturn_needs_dim_visual_sync(game.dim)
        {
            self.dim_visuals
                .insert(game.dim, game.rreturn_capture_dim_visual());
            self.pools_dirty = true;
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
            || chunks_touch_cursor != self.last_chunks_touch_cursor
        {
            let extracted = self.extract_and_advance_chunk_deltas(game, chunks_membership_rev);
            block_deltas = extracted.0;
            section_swaps = extracted.1;
            biome_deltas = extracted.2;
            light_deltas = extracted.3;
        }
        let t_deltas = t_deltas_0.elapsed();

        let t_entity_0 = std::time::Instant::now();
        let prev_mob_tpls = self.entity_pool.mob_templates.len();
        self.entity_pool.observe(game, now);
        if self.entity_pool.mob_templates.len() != prev_mob_tpls {
            self.pools_dirty = true;
        }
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
        let cursor_pos = game.cursor();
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
        let vignette_brightness = game.screen_fx.vignette_brightness;
        let mut live_vfx = capture_client_visual_fx(game);
        live_vfx.screen_fx.vignette_brightness = 1.0;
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
            self.pools_dirty = true;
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

        let ent_poses = self.capture_ring_entity_poses(game, now);
        let dyn_entities = ent_poses.dyn_entities;
        let paintings = ent_poses.paintings;
        let item_frames = ent_poses.item_frames;
        let armor_stands = ent_poses.armor_stands;
        let cushions = ent_poses.cushions;
        let others = ent_poses.others;
        let dragon = ent_poses.dragon;
        let breath_clouds = ent_poses.breath_clouds;
        let fangs = ent_poses.fangs;
        let thrown_potions = ent_poses.thrown_potions;
        let hook = ent_poses.hook;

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
        if self.startup_pools_resolved
            && !self.pending_disk_particles.is_empty()
            && game.particles.live().next().is_some()
        {
            self.hydrate_pending_particles_if_needed(game);
        }
        let prev_part_tpls = self.particle_templates.len();
        let particle_states = self.track_live_particles(game);
        if self.particle_templates.len() != prev_part_tpls {
            self.pools_dirty = true;
        }
        let live_particle_count = particle_states.len();
        let elder_guardians = game.particles.elder_guardians().to_vec();

        let sounds = self.capture_ring_audio_sounds(game);
        let max_ticks = scrub_max_history_ticks();
        self.maybe_incremental_spill(game, now);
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
        if evicted_any {
            self.prune_sealed_world_deltas();
            if self.evictions_since_gc >= 120 {
                self.gc_entity_pool();
            }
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

        let boss_overlay = if let Some(prev) = &self.last_boss_overlay
            && cli_boss_overlay_eq(prev, &game.boss_overlay)
        {
            Arc::clone(prev)
        } else {
            let empty_bo = empty_boss_overlay();
            let arc = if cli_boss_overlay_eq(&empty_bo, &game.boss_overlay) {
                empty_bo
            } else {
                Arc::new(game.boss_overlay.clone())
            };
            self.last_boss_overlay = Some(Arc::clone(&arc));
            arc
        };
        let be_anims = if game.be_anims.chests.is_empty()
            && game.be_anims.books.is_empty()
            && game.be_anims.shulkers.is_empty()
            && game.be_anims.bells.is_empty()
            && game.be_anims.conduits.is_empty()
            && game.be_anims.skulls.is_empty()
            && game.be_anims.pots.is_empty()
            && game.be_anims.gateways.is_empty()
        {
            self.last_be_anims = None;
            empty_client_be_anims()
        } else if let Some(prev) = &self.last_be_anims
            && prev.chests == game.be_anims.chests
            && prev.books == game.be_anims.books
            && prev.shulkers == game.be_anims.shulkers
            && prev.bells == game.be_anims.bells
            && prev.conduits == game.be_anims.conduits
            && prev.skulls == game.be_anims.skulls
            && prev.pots == game.be_anims.pots
            && prev.gateways == game.be_anims.gateways
        {
            Arc::clone(prev)
        } else {
            let mut snap = BlockEntityAnims::default();
            snap.chests = game.be_anims.chests.clone();
            snap.books = game.be_anims.books.clone();
            snap.shulkers = game.be_anims.shulkers.clone();
            snap.bells = game.be_anims.bells.clone();
            snap.conduits = game.be_anims.conduits.clone();
            snap.skulls = game.be_anims.skulls.clone();
            snap.pots = game.be_anims.pots.clone();
            snap.gateways = game.be_anims.gateways.clone();
            let arc = Arc::new(snap);
            self.last_be_anims = Some(Arc::clone(&arc));
            arc
        };

        let rare_cand = TickFrameRare {
            weather: game.world.weather,
            border,
            boss_overlay,
            sculk_darkness: game.sculk.darkness,
            flash: game.flash,
            be_anims,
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
            player_sprinting,
            player_hurt_time,
            player_hurt_dir,
            player_game_mode,
            player_previous_game_mode,
            player_experience,
            player_acting_abilities,
            player_abilities,
            paintings,
            item_frames,
            armor_stands,
            cushions,
            others,
            breath_clouds,
            fangs,
            arm_swing,
            fov_modifier,
            carried,
            craft_grid,
            ender_items,
            visible_hands,
            hands_replaced,
            cursor_pos,
            pointer_captured,
            ui,
            open_container_bes,
            visual_fx,
        };
        let rare = if let Some(prev) = &self.last_rare
            && tick_frame_rare_eq(prev, &rare_cand)
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(rare_cand);
            self.last_rare = Some(Arc::clone(&arc));
            arc
        };

        let world_deltas = if block_deltas.is_empty()
            && section_swaps.is_empty()
            && biome_deltas.is_empty()
            && light_deltas.is_empty()
        {
            WorldDeltasRef::None
        } else {
            WorldDeltasRef::Inline(Box::new(TickWorldDeltas {
                block_deltas,
                section_swaps,
                biome_deltas,
                light_deltas,
            }))
        };

        let moving_pistons = &game.world.moving_pistons;
        let misc = if spawner_spins.is_empty()
            && moving_pistons.is_empty()
            && thrown_potions.is_empty()
            && hook.is_none()
            && break_progress.is_empty()
            && elder_guardians.is_empty()
            && sounds.is_empty()
            && game.inv_drag.is_none()
            && dragon.is_none()
        {
            None
        } else {
            Some(Box::new(TickFrameMisc {
                spawner_spins: spawner_spins.into_boxed_slice(),
                moving_pistons: moving_pistons.clone().into_boxed_slice(),
                thrown_potions: thrown_potions.into_boxed_slice(),
                hook: hook.map(Box::new),
                break_progress: break_progress.into_boxed_slice(),
                elder_guardians: elder_guardians.into_boxed_slice(),
                sounds: sounds.into_boxed_slice(),
                inv_drag: game.inv_drag.clone().map(Box::new),
                dragon: dragon.map(Box::new),
            }))
        };

        self.frames.push_back(TickHistoryFrame {
            game_time: now,
            dim: game.dim,
            day_time: game.world.day_time,
            player_pos: p_pos,
            player_yaw: p_yaw,
            player_pitch: p_pitch,
            avatar_walk_dist,
            avatar_bob,
            vignette_brightness,
            mobs: MobPoseFrameRef::Inline(mobs),
            particles: ParticleFrameRef::Inline(particle_states),
            rare,
            dyn_entities,
            world_deltas,
            misc,
        });
        if let Some(first_t) = self.frames.front().map(|f| f.game_time) {
            trim_client_continuity_before(first_t);
            let keep_after = self.time_range().map(|(dmin, _)| dmin).unwrap_or(first_t);
            self.unloaded_chunks.retain(|_, (t, _)| *t >= keep_after);
            self.pending_disk_unloaded_chunks
                .retain(|&(_, _, _, t, _)| t >= keep_after);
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
