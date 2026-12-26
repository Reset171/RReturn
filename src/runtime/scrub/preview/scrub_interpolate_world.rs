use super::super::{game_mode::mode_from_id, Game};
use super::rrtl::{MobPoseRecord, ParticleTickState};
use super::scrub::ensure_scrub_pointer_free;
use super::scrub_hud::set_scrub_virtual_cursor;
use super::scrub_spline::{spline_angle_f32, spline_clamped_f32, spline_pos3};
use super::scrub_visual_fx::{
    apply_client_visual_fx_preview, apply_interpolated_armor_stands, apply_interpolated_be_anims,
    apply_interpolated_breath_and_fangs, apply_interpolated_dragon_preview,
    apply_interpolated_moving_pistons,
};
use super::scrub_timeline::{
    EntityPoseRecord, sync_mob_appearance_from_template, with_scrub_ring, with_scrub_ring_mut,
};
use super::types::*;
use super::ui_snapshot::*;
use horizon_client::{
    block_entity_anim::ChestLid,
    containers::BlockEntity,
    fast_hash::FxHashMap,
    particles::Particle,
};
use horizon_core::geometry::Vec3;
use horizon_world::registry::BlockStateId;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::Arc;


use super::scrub_interpolate::*;

thread_local! {
    static LAST_STATIC_ENT_PTRS: std::cell::Cell<(usize, usize, usize, usize)> =
        const { std::cell::Cell::new((0, 0, 0, 0)) };
    static LAST_LOSSLESS_PARTICLE_KEY: std::cell::Cell<Option<(Dim, i64, i64, u8)>> =
        const { std::cell::Cell::new(None) };
}

pub fn reset_lossless_particle_cache() {
    LAST_LOSSLESS_PARTICLE_KEY.with(|c| c.set(None));
}

pub fn apply_interpolated_static_and_fx(
    game: &mut Game<'_>,
    left_frame: &TickHistoryFrame,
    right_frame: &TickHistoryFrame,
    chosen_frame: &TickHistoryFrame,
    left_particles: &[ParticleTickState],
    right_particles: &[ParticleTickState],
    alpha: f32,
    target_time: f64,
    player_inventory: bool,
    player_motion: bool,
) -> u64 {
    let a64 = f64::from(alpha);
    let lr = &left_frame.rare;
    let rr = &right_frame.rare;
    let cr = &chosen_frame.rare;
    let cur_ptrs = (
        Arc::as_ptr(&cr.paintings) as usize,
        Arc::as_ptr(&cr.item_frames) as usize,
        Arc::as_ptr(&cr.cushions) as usize,
        Arc::as_ptr(&cr.others) as usize,
    );
    let prev_ptrs = LAST_STATIC_ENT_PTRS.with(|c| c.get());
    if cur_ptrs.0 != prev_ptrs.0 {
        game.paintings.clear();
        for p in cr.paintings.iter() {
            game.paintings.push(p.clone());
        }
    }
    if cur_ptrs.1 != prev_ptrs.1 {
        game.item_frames.clear();
        for f in cr.item_frames.iter() {
            game.item_frames.push(f.clone());
        }
    }

    apply_interpolated_armor_stands(
        game,
        &lr.armor_stands,
        &rr.armor_stands,
        alpha,
    );

    if cur_ptrs.2 != prev_ptrs.2 {
        game.cushions.clear();
        for c in cr.cushions.iter() {
            game.cushions.push(c.clone());
        }
    }
    if cur_ptrs.3 != prev_ptrs.3 {
        game.others.clear();
        for o in cr.others.iter() {
            game.others.push(o.clone());
        }
    }
    LAST_STATIC_ENT_PTRS.with(|c| c.set(cur_ptrs));

    apply_interpolated_dragon_preview(
        game,
        left_frame.dragon(),
        right_frame.dragon(),
        alpha,
    );
    apply_interpolated_breath_and_fangs(
        game,
        &lr.breath_clouds,
        &rr.breath_clouds,
        &lr.fangs,
        &rr.fangs,
        alpha,
    );

    let potion_poses = interpolate_thrown_potions(
        left_frame.thrown_potions(),
        right_frame.thrown_potions(),
        alpha,
    );
    with_scrub_ring(|ring| {
        game.potions
            .rreturn_apply_thrown_preview(&ring.entity_pool.thrown_potions, &potion_poses);
    });

    match (left_frame.hook(), right_frame.hook()) {
        (Some(lh), Some(rh)) if lh.id == rh.id => {
            let hpos = [
                lerp_f64(lh.pos[0], rh.pos[0], a64),
                lerp_f64(lh.pos[1], rh.pos[1], a64),
                lerp_f64(lh.pos[2], rh.pos[2], a64),
            ];
            game.rreturn_restore_hook_full(
                lh.id,
                hpos,
                hpos,
                [0.0; 3],
                0,
                if alpha > 0.5 { rh.nibble } else { lh.nibble },
                0,
                0,
                0.0,
                true,
                if alpha > 0.5 { rh.bobbing } else { lh.bobbing },
            );
        }
        (Some(lh), _) if alpha <= 0.5 => {
            game.rreturn_restore_hook_full(
                lh.id,
                lh.pos,
                lh.pos,
                [0.0; 3],
                0,
                lh.nibble,
                0,
                0,
                0.0,
                true,
                lh.bobbing,
            );
        }
        (_, Some(rh)) if alpha > 0.5 => {
            game.rreturn_restore_hook_full(
                rh.id,
                rh.pos,
                rh.pos,
                [0.0; 3],
                0,
                rh.nibble,
                0,
                0,
                0.0,
                true,
                rh.bobbing,
            );
        }
        _ => {
            game.hook.discard();
        }
    }

    if let Some(r) = game.remote.as_mut() {
        r.stepped.clear();
        r.lerps.clear();
        r.cart_lerps.clear();
        r.head_lerps.clear();
    }

    game.destroying.clear();
    for bp in chosen_frame.break_progress() {
        game.destroying
            .insert(bp.breaker, (bp.pos, bp.stage, left_frame.game_time));
    }

    let handled_hand = apply_hand_continuity_to_preview(
        game,
        left_frame.game_time,
        right_frame.game_time,
        alpha,
        player_inventory,
        player_motion,
    );
    if !handled_hand && player_motion {
        let chosen_swing = &cr.arm_swing;
        if chosen_swing.swinging {
            let anim = lerp_f32(
                lr.arm_swing.animation,
                rr.arm_swing.animation,
                alpha,
            );
            let duration = chosen_swing.duration.max(1);
            game.swing.current = Some(horizon_client::first_person::SwingDescription {
                hand: if chosen_swing.hand == 1 {
                    horizon_client::first_person::Hand::Off
                } else {
                    horizon_client::first_person::Hand::Main
                },
                animation: horizon_client::first_person::SwingAnimation::DEFAULT,
                duration_ticks: duration,
            });
            game.swing.animation = anim;
            game.swing.old_animation = anim;
            game.swing.ticks = chosen_swing.ticks.clamp(0, duration);
        } else {
            game.swing.current = None;
            game.swing.animation = 0.0;
            game.swing.old_animation = 0.0;
            game.swing.ticks = 0;
        }
        game.heights.main = lerp_f32(
            lr.arm_swing.height_main,
            rr.arm_swing.height_main,
            alpha,
        );
        game.heights.old_main = game.heights.main;
        game.heights.off = lerp_f32(
            lr.arm_swing.height_off,
            rr.arm_swing.height_off,
            alpha,
        );
        game.heights.old_off = game.heights.off;
    }

    let t_part_0 = std::time::Instant::now();
    if !apply_particle_continuity_to_game(
        game,
        left_frame.game_time,
        right_frame.game_time,
        alpha,
        chosen_frame.dim,
        target_time.to_bits(),
        false,
    ) {
        let phase = preview_particle_phase(left_frame.game_time, right_frame.game_time, alpha);
        let pkey = (chosen_frame.dim, left_frame.game_time, right_frame.game_time, phase);
        let same_lossless = LAST_LOSSLESS_PARTICLE_KEY.with(|c| c.get() == Some(pkey));
        if !same_lossless {
            let sub_tick =
                left_frame.game_time != right_frame.game_time && alpha > 1e-4 && alpha < 1.0 - 1e-4;
            let interpolated_particles = interpolate_lossless_particles(
                left_particles,
                right_particles,
                alpha,
                sub_tick,
            );
            game.particles.clear();
            for p in interpolated_particles {
                game.particles.push(p);
            }
            for _ in 0..chosen_frame.elder_guardians().len() {
                game.particles.elder_guardian();
            }
            let world = &game.world;
            let facts = game.res.facts();
            let collision = game.res.collision();
            let player_vel = game
                .player
                .as_ref()
                .map(|p| ([p.position.x, p.position.y, p.position.z], p.velocity.y));
            let level = horizon_client::particles::ParticleLevel {
                world,
                facts,
                collision,
                player: player_vel,
                cached_chunk: std::cell::Cell::new(None),
            };
            game.particles.tick(&level);
            game.particles.sounds.clear();
            LAST_LOSSLESS_PARTICLE_KEY.with(|c| c.set(Some(pkey)));
        }
    } else {
        LAST_LOSSLESS_PARTICLE_KEY.with(|c| c.set(None));
        for _ in 0..chosen_frame.elder_guardians().len() {
            game.particles.elder_guardian();
        }
    }
    t_part_0.elapsed().as_micros() as u64
}

pub fn interpolate_lossless_particles(
    left_states: &[ParticleTickState],
    right_states: &[ParticleTickState],
    alpha: f32,
    sub_tick: bool,
) -> Vec<Particle> {
    if left_states.is_empty() && right_states.is_empty() {
        return Vec::new();
    }
    let a64 = f64::from(alpha);
    let mut right_map: FxHashMap<u32, &ParticleTickState> = FxHashMap::default();
    for r in right_states {
        right_map.insert(r.id, r);
    }

    with_scrub_ring(|ring| {
        let mut out = Vec::with_capacity(left_states.len().max(right_states.len()));
        let mut seen = HashSet::with_capacity(left_states.len());

        for l in left_states {
            let Some(template) = ring.particle_templates.get(l.template_id as usize) else {
                continue;
            };
            seen.insert(l.id);
            let mut p = template.clone();
            if let Some(r) = right_map.get(&l.id) {
                if sub_tick {
                    p.previous = l.pos;
                    p.position = r.pos;
                } else {
                    let pos = if alpha > 0.5 { r.pos } else { l.pos };
                    p.position = pos;
                    p.previous = pos;
                }
                p.velocity = [
                    lerp_f64(l.vel[0], r.vel[0], a64),
                    lerp_f64(l.vel[1], r.vel[1], a64),
                    lerp_f64(l.vel[2], r.vel[2], a64),
                ];
                p.size = lerp_f32(l.size, r.size, alpha);
                p.rgba = [
                    lerp_f32(l.rgba[0], r.rgba[0], alpha),
                    lerp_f32(l.rgba[1], r.rgba[1], alpha),
                    lerp_f32(l.rgba[2], r.rgba[2], alpha),
                    lerp_f32(l.rgba[3], r.rgba[3], alpha),
                ];
                p.age = if alpha > 0.5 { r.age } else { l.age };
                out.push(p);
            } else if alpha <= 0.5 {
                if sub_tick {
                    p.previous = l.pos;
                    p.position = [l.pos[0] + l.vel[0], l.pos[1] + l.vel[1], l.pos[2] + l.vel[2]];
                } else {
                    p.position = l.pos;
                    p.previous = l.pos;
                }
                p.velocity = l.vel;
                p.size = l.size;
                p.rgba = l.rgba;
                p.age = l.age;
                out.push(p);
            }
        }

        if alpha > 0.5 {
            for r in right_states {
                if seen.contains(&r.id) {
                    continue;
                }
                let Some(template) = ring.particle_templates.get(r.template_id as usize) else {
                    continue;
                };
                let mut p = template.clone();
                if sub_tick {
                    p.previous = [r.pos[0] - r.vel[0], r.pos[1] - r.vel[1], r.pos[2] - r.vel[2]];
                    p.position = r.pos;
                } else {
                    p.position = r.pos;
                    p.previous = r.pos;
                }
                p.velocity = r.vel;
                p.size = r.size;
                p.rgba = r.rgba;
                p.age = r.age;
                out.push(p);
            }
        }

        out
    })
}

fn ensure_preview_unloaded_chunks(
    game: &mut Game<'_>,
    dim: Dim,
    pos: [f64; 3],
    target_tick: i64,
) {
    let pcx = (pos[0].floor() as i32) >> 4;
    let pcz = (pos[2].floor() as i32) >> 4;
    let radius = (game.streaming.radius as i32).clamp(2, 8);
    let mut to_insert: Vec<((i32, i32), i64, Arc<horizon_client::chunk::Chunk>)> = Vec::new();
    with_scrub_ring_mut(|ring| {
        ring.hydrate_disk_unloaded_chunks_if_needed();
        if ring.unloaded_chunks.is_empty() {
            return;
        }
        for (&(d, cx, cz), (unload_tick, chunk_arc)) in &ring.unloaded_chunks {
            if d != dim || *unload_tick < target_tick {
                continue;
            }
            if (cx - pcx).abs() <= radius
                && (cz - pcz).abs() <= radius
                && !game.world.chunks.contains_key(&(cx, cz))
            {
                to_insert.push(((cx, cz), *unload_tick, Arc::clone(chunk_arc)));
            }
        }
    });
    if to_insert.is_empty() {
        return;
    }
    let min_y = game.world.shape.min_y;
    for ((cx, cz), unload_tick, chunk_arc) in to_insert {
        let mut chunk = (*chunk_arc).clone();
        if unload_tick > target_tick {
            with_scrub_ring(|ring| {
                ring.visit_deltas_backward(
                    unload_tick,
                    target_tick,
                    Some(dim),
                    |_gt, _d, bds, ssws, bms, lds| {
                        for swap in ssws.iter().rev() {
                            if swap.cx == cx && swap.cz == cz && swap.s_idx < chunk.sections.len() {
                                let mut values = [0u32; 4096];
                                swap.old_section.unpack(&mut values);
                                chunk.replace_blocks(swap.s_idx, &values);
                                chunk.sections[swap.s_idx] = Arc::clone(&swap.old_section);
                            }
                        }
                        for b in bms.iter().rev() {
                            if b.cx == cx && b.cz == cz && b.s_idx < chunk.sections.len() {
                                Arc::make_mut(&mut chunk.sections[b.s_idx]).biomes =
                                    b.old_biomes.clone();
                            }
                        }
                        for l in lds.iter().rev() {
                            if l.cx == cx && l.cz == cz && l.s_idx < chunk.sections.len() {
                                Arc::make_mut(&mut chunk.sections[l.s_idx]).light =
                                    l.old_light.clone();
                            }
                        }
                        for d in bds.iter().rev() {
                            if (d.x >> 4) == cx && (d.z >> 4) == cz && d.y >= min_y {
                                chunk.set(d.x & 15, d.y, d.z & 15, d.old_state);
                            }
                        }
                    },
                );
            });
        }
        game.streaming.insert_remote(&mut game.world, chunk);
        PREVIEW_TEMP_CHUNKS.with(|c| {
            c.borrow_mut().insert((cx, cz));
        });
    }
    game.world.revision = game.world.revision.wrapping_add(1);
}

fn mark_section_dirty_3x3(game: &mut Game<'_>, cx: i32, s_idx: usize, cz: i32) {
    let num_sections = game.world.layout().sections() as i32;
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let s = s_idx as i32 + dy;
                if (0..num_sections).contains(&s) {
                    game.world.dirty_sections.insert((cx + dx, s, cz + dz));
                }
            }
        }
    }
}

pub fn apply_block_rewind_to_game(game: &mut Game<'_>, from_tick: i64, to_tick: i64) {
    if from_tick == to_tick {
        return;
    }

    let current_dim = game.dim;
    let min_y = game.world.shape.min_y;
    let num_sections = game.world.layout().sections();
    let is_backward = to_tick < from_tick;

    let mut coalesced_blocks: FxHashMap<(i32, i32, i32), (u32, i64)> = FxHashMap::default();
    let mut section_swaps: FxHashMap<(i32, i32, usize), Arc<horizon_client::chunk::Section>> =
        FxHashMap::default();
    let mut swap_ticks: FxHashMap<(i32, i32, usize), i64> = FxHashMap::default();
    let mut biome_swaps: FxHashMap<(i32, i32, usize), PalettedContainer> =
        FxHashMap::default();
    let mut light_swaps: FxHashMap<(i32, i32, usize), Light> = FxHashMap::default();

    with_scrub_ring(|ring| {
        if ring.time_range().is_none() {
            return;
        }
        if is_backward {
            ring.visit_deltas_backward(
                from_tick,
                to_tick,
                Some(current_dim),
                |gt, _d, bds, ssws, bms, lds| {
                    for swap in ssws.iter().rev() {
                        let key = (swap.cx, swap.cz, swap.s_idx);
                        section_swaps.insert(key, Arc::clone(&swap.old_section));
                        swap_ticks.insert(key, gt);
                    }
                    for b in bms.iter().rev() {
                        biome_swaps.insert((b.cx, b.cz, b.s_idx), b.old_biomes.clone());
                    }
                    for l in lds.iter().rev() {
                        light_swaps.insert((l.cx, l.cz, l.s_idx), l.old_light.clone());
                    }
                    for delta in bds.iter().rev() {
                        coalesced_blocks.insert(
                            (delta.x, delta.y, delta.z),
                            (delta.old_state, gt),
                        );
                    }
                },
            );
        } else {
            ring.visit_deltas_forward(
                from_tick,
                to_tick,
                Some(current_dim),
                |gt, _d, bds, ssws, bms, lds| {
                    for swap in ssws.iter() {
                        let key = (swap.cx, swap.cz, swap.s_idx);
                        section_swaps.insert(key, Arc::clone(&swap.new_section));
                        swap_ticks.insert(key, gt);
                    }
                    for b in bms.iter() {
                        biome_swaps.insert((b.cx, b.cz, b.s_idx), b.new_biomes.clone());
                    }
                    for l in lds.iter() {
                        light_swaps.insert((l.cx, l.cz, l.s_idx), l.new_light.clone());
                    }
                    for delta in bds.iter() {
                        coalesced_blocks.insert(
                            (delta.x, delta.y, delta.z),
                            (delta.new_state, gt),
                        );
                    }
                },
            );
        }
    });

    let mut any_world_change = false;
    if !section_swaps.is_empty() {
        let mut by_chunk: FxHashMap<(i32, i32), Vec<(usize, Arc<horizon_client::chunk::Section>)>> =
            FxHashMap::default();
        for ((cx, cz, s_idx), target_sec) in section_swaps {
            by_chunk.entry((cx, cz)).or_default().push((s_idx, target_sec));
        }
        for ((cx, cz), secs) in by_chunk {
            if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)).cloned() {
                let mut chunk = (*live_chunk).clone();
                let mut chunk_changed = false;
                for (s_idx, target_sec) in secs {
                    if let Some(cur_sec) = chunk.sections.get(s_idx)
                        && !Arc::ptr_eq(cur_sec, &target_sec)
                    {
                        let mut values = [0u32; 4096];
                        target_sec.unpack(&mut values);
                        chunk.replace_blocks(s_idx, &values);
                        chunk.sections[s_idx] = target_sec;
                        mark_section_dirty_3x3(game, cx, s_idx, cz);
                        chunk_changed = true;
                    }
                }
                if chunk_changed {
                    game.world.chunks.insert((cx, cz), Arc::new(chunk));
                    game.world.modified.insert((cx, cz));
                    for dz in -1..=1 {
                        for dx in -1..=1 {
                            game.world.dirty_light.insert((cx + dx, cz + dz));
                        }
                    }
                    any_world_change = true;
                }
            }
        }
        if any_world_change {
            game.world.revision = game.world.revision.wrapping_add(1);
        }
    }

    for ((x, y, z), (state_id, delta_tick)) in coalesced_blocks {
        let rel_y = y - min_y;
        if rel_y >= 0 {
            let s_idx = (rel_y >> 4) as usize;
            if s_idx < num_sections {
                let cx = x >> 4;
                let cz = z >> 4;
                if let Some(&swap_tick) = swap_ticks.get(&(cx, cz, s_idx)) {
                    if is_backward && delta_tick >= swap_tick {
                        continue;
                    }
                    if !is_backward && delta_tick <= swap_tick {
                        continue;
                    }
                }
            }
        }
        if game.world.set(x, y, z, BlockStateId(state_id)).is_ok() {
            any_world_change = true;
        }
    }

    if !biome_swaps.is_empty() {
        for ((cx, cz, s_idx), target_biomes) in biome_swaps {
            if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)).cloned() {
                let mut chunk = (*live_chunk).clone();
                if let Some(sec_arc) = chunk.sections.get_mut(s_idx) {
                    Arc::make_mut(sec_arc).biomes = target_biomes;
                }
                game.world.chunks.insert((cx, cz), Arc::new(chunk));
                mark_section_dirty_3x3(game, cx, s_idx, cz);
                any_world_change = true;
            }
        }
        game.world.revision = game.world.revision.wrapping_add(1);
    }

    if !light_swaps.is_empty() {
        for ((cx, cz, s_idx), target_light) in light_swaps {
            if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)).cloned() {
                let mut chunk = (*live_chunk).clone();
                let mut changed = false;
                if let Some(sec_arc) = chunk.sections.get_mut(s_idx)
                    && !sec_arc.light.same_as(&target_light)
                {
                    Arc::make_mut(sec_arc).light = target_light;
                    changed = true;
                }
                if changed {
                    game.world.chunks.insert((cx, cz), Arc::new(chunk));
                    mark_section_dirty_3x3(game, cx, s_idx, cz);
                    any_world_change = true;
                }
            }
        }
        if any_world_change {
            game.world.revision = game.world.revision.wrapping_add(1);
        }
    }
}