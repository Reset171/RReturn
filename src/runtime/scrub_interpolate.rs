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
    EntityPoseRecord, sync_mob_appearance_from_template, with_scrub_ring,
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

thread_local! {
    static LAST_PREVIEW_UI: RefCell<Option<Arc<ClientUiSnapshot>>> = const { RefCell::new(None) };
    static LAST_PREVIEW_BES: RefCell<Option<Arc<Vec<((i32, i32, i32), BlockEntity)>>>> = const { RefCell::new(None) };
    static PREVIEW_TEMP_CHUNKS: RefCell<HashSet<(i32, i32)>> = RefCell::new(HashSet::new());
    static LAST_APPLIED_PREVIEW_STATE: Cell<Option<(Dim, u64, f32)>> = const { Cell::new(None) };
    static LAST_STATIC_ENT_PTRS: Cell<(usize, usize, usize, usize)> = const { Cell::new((0, 0, 0, 0)) };
    static PREVIEW_CACHE_HITS: Cell<u64> = const { Cell::new(0) };
}

pub fn preview_temp_chunks_count() -> usize {
    PREVIEW_TEMP_CHUNKS.with(|c| c.borrow().len())
}

pub fn scrub_preview_cache_hits() -> u64 {
    PREVIEW_CACHE_HITS.with(|c| c.get())
}

pub fn reset_scrub_preview_cache_hits() {
    PREVIEW_CACHE_HITS.with(|c| c.set(0));
}

pub fn clear_preview_temp_chunks(game: &mut Game<'_>) {
    let extras: Vec<(i32, i32)> = PREVIEW_TEMP_CHUNKS.with(|c| c.borrow_mut().drain().collect());
    if !extras.is_empty() {
        game.rreturn_forget_extra_chunks(&extras);
    }
}

pub fn reset_scrub_ui_preview_cache() {
    LAST_PREVIEW_UI.with(|c| *c.borrow_mut() = None);
    LAST_PREVIEW_BES.with(|c| *c.borrow_mut() = None);
    PREVIEW_TEMP_CHUNKS.with(|c| c.borrow_mut().clear());
    LAST_APPLIED_PREVIEW_STATE.with(|c| c.set(None));
    LAST_STATIC_ENT_PTRS.with(|c| c.set((0, 0, 0, 0)));
    reset_chat_restore_cache();
}

#[derive(Clone, Copy, Debug)]
pub struct InterpolatedMobPose {
    pub template_idx: u32,
    pub pos: [f64; 3],
    pub yaw: f32,
    pub body_yaw: f32,
    pub head_yaw: f32,
    pub head_pitch: f32,
    pub limb_position: f32,
    pub limb_speed: f32,
    pub attack_anim: f32,
    pub prev_swell: i32,
    pub swell: f32,
    pub health: f32,
    pub alive: bool,
    pub hurt_time: i32,
    pub death_time: i32,
    pub sheared: bool,
    pub color: u8,
    pub size: i32,
    pub profession: u8,
    pub villager_level: i32,
    pub variant: u8,
    pub variant2: u8,
    pub variant3: u8,
    pub age: i32,
    pub sitting: bool,
    pub sitting_pose: bool,
    pub charged: bool,
    pub invisible: bool,
    pub glowing: bool,
    pub fire_ticks: i32,
}

fn interpolated_pose_from_record(r: &MobPoseRecord) -> InterpolatedMobPose {
    InterpolatedMobPose {
        template_idx: r.template_idx,
        pos: r.pos,
        yaw: r.yaw,
        body_yaw: r.body_yaw,
        head_yaw: r.head_yaw,
        head_pitch: r.head_pitch,
        limb_position: r.limb_position,
        limb_speed: r.limb_speed,
        attack_anim: r.attack_anim,
        prev_swell: r.swell.round() as i32,
        swell: r.swell,
        health: r.health,
        alive: r.alive,
        hurt_time: r.hurt_time,
        death_time: r.death_time,
        sheared: r.sheared,
        color: r.color,
        size: r.size,
        profession: r.profession,
        villager_level: r.villager_level,
        variant: r.variant,
        variant2: r.variant2,
        variant3: r.variant3,
        age: r.age,
        sitting: r.sitting,
        sitting_pose: r.sitting_pose,
        charged: r.charged,
        invisible: r.invisible,
        glowing: r.glowing,
        fire_ticks: r.fire_ticks,
    }
}

#[inline]
pub fn lerp_f64(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[inline]
pub fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub fn wrap_degrees(deg: f32) -> f32 {
    let mut d = deg % 360.0;
    if d >= 180.0 {
        d -= 360.0;
    }
    if d < -180.0 {
        d += 360.0;
    }
    d
}

#[inline]
pub fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    a + wrap_degrees(b - a) * t
}

pub fn interpolate_mob_pose_spline(
    prev: Option<&MobPoseRecord>,
    left: &MobPoseRecord,
    right: &MobPoseRecord,
    next: Option<&MobPoseRecord>,
    alpha: f32,
) -> InterpolatedMobPose {
    let a64 = f64::from(alpha);
    let pick_right = alpha > 0.5;
    let p0 = prev.map_or(left.pos, |p| p.pos);
    let p3 = next.map_or(right.pos, |n| n.pos);
    let yaw0 = prev.map_or(left.yaw, |p| p.yaw);
    let yaw3 = next.map_or(right.yaw, |n| n.yaw);
    let byaw0 = prev.map_or(left.body_yaw, |p| p.body_yaw);
    let byaw3 = next.map_or(right.body_yaw, |n| n.body_yaw);
    let hyaw0 = prev.map_or(left.head_yaw, |p| p.head_yaw);
    let hyaw3 = next.map_or(right.head_yaw, |n| n.head_yaw);
    let hp0 = prev.map_or(left.head_pitch, |p| p.head_pitch);
    let hp3 = next.map_or(right.head_pitch, |n| n.head_pitch);
    InterpolatedMobPose {
        template_idx: if pick_right {
            right.template_idx
        } else {
            left.template_idx
        },
        pos: spline_pos3(p0, left.pos, right.pos, p3, a64, 6.0),
        yaw: spline_angle_f32(yaw0, left.yaw, right.yaw, yaw3, alpha),
        body_yaw: spline_angle_f32(byaw0, left.body_yaw, right.body_yaw, byaw3, alpha),
        head_yaw: spline_angle_f32(hyaw0, left.head_yaw, right.head_yaw, hyaw3, alpha),
        head_pitch: spline_clamped_f32(hp0, left.head_pitch, right.head_pitch, hp3, alpha, 90.0),
        limb_position: lerp_f32(left.limb_position, right.limb_position, alpha),
        limb_speed: lerp_f32(left.limb_speed, right.limb_speed, alpha),
        attack_anim: lerp_f32(left.attack_anim, right.attack_anim, alpha),
        prev_swell: left.swell.round() as i32,
        swell: right.swell,
        health: lerp_f32(left.health, right.health, alpha),
        alive: if pick_right { right.alive } else { left.alive },
        hurt_time: lerp_f32(left.hurt_time as f32, right.hurt_time as f32, alpha).round() as i32,
        death_time: lerp_f32(left.death_time as f32, right.death_time as f32, alpha).round() as i32,
        sheared: if pick_right {
            right.sheared
        } else {
            left.sheared
        },
        color: if pick_right { right.color } else { left.color },
        size: if pick_right { right.size } else { left.size },
        profession: if pick_right { right.profession } else { left.profession },
        villager_level: if pick_right { right.villager_level } else { left.villager_level },
        variant: if pick_right { right.variant } else { left.variant },
        variant2: if pick_right { right.variant2 } else { left.variant2 },
        variant3: if pick_right { right.variant3 } else { left.variant3 },
        age: if pick_right { right.age } else { left.age },
        sitting: if pick_right { right.sitting } else { left.sitting },
        sitting_pose: if pick_right { right.sitting_pose } else { left.sitting_pose },
        charged: if pick_right { right.charged } else { left.charged },
        invisible: if pick_right {
            right.invisible
        } else {
            left.invisible
        },
        glowing: if pick_right { right.glowing } else { left.glowing },
        fire_ticks: lerp_f32(left.fire_ticks as f32, right.fire_ticks as f32, alpha).round() as i32,
    }
}

pub fn interpolate_mob_pose(
    left: &MobPoseRecord,
    right: &MobPoseRecord,
    alpha: f32,
) -> InterpolatedMobPose {
    interpolate_mob_pose_spline(None, left, right, None, alpha)
}

fn interpolate_entity_poses_spline(
    prev: &[EntityPoseRecord],
    left: &[EntityPoseRecord],
    right: &[EntityPoseRecord],
    next: &[EntityPoseRecord],
    alpha: f32,
) -> FxHashMap<u32, EntityPoseRecord> {
    let a64 = f64::from(alpha);
    let sub_tick = alpha > 1e-4 && alpha < 1.0 - 1e-4;
    let mut prev_map: FxHashMap<u32, &EntityPoseRecord> = FxHashMap::default();
    let mut next_map: FxHashMap<u32, &EntityPoseRecord> = FxHashMap::default();
    if sub_tick {
        for p in prev {
            prev_map.insert(p.id, p);
        }
        for n in next {
            next_map.insert(n.id, n);
        }
    }
    let mut right_map: FxHashMap<u32, &EntityPoseRecord> = FxHashMap::default();
    for r in right {
        right_map.insert(r.id, r);
    }
    let mut out = FxHashMap::default();
    for l in left {
        if let Some(r) = right_map.get(&l.id) {
            let p0 = prev_map.get(&l.id).map_or(l.pos, |p| p.pos);
            let p3 = next_map.get(&l.id).map_or(r.pos, |n| n.pos);
            let y0 = prev_map.get(&l.id).map_or(l.yaw, |p| p.yaw);
            let y3 = next_map.get(&l.id).map_or(r.yaw, |n| n.yaw);
            let pt0 = prev_map.get(&l.id).map_or(l.pitch, |p| p.pitch);
            let pt3 = next_map.get(&l.id).map_or(r.pitch, |n| n.pitch);
            out.insert(
                l.id,
                EntityPoseRecord {
                    id: l.id,
                    pos: if sub_tick {
                        spline_pos3(p0, l.pos, r.pos, p3, a64, 8.0)
                    } else {
                        [
                            lerp_f64(l.pos[0], r.pos[0], a64),
                            lerp_f64(l.pos[1], r.pos[1], a64),
                            lerp_f64(l.pos[2], r.pos[2], a64),
                        ]
                    },
                    vel: [
                        lerp_f64(l.vel[0], r.vel[0], a64),
                        lerp_f64(l.vel[1], r.vel[1], a64),
                        lerp_f64(l.vel[2], r.vel[2], a64),
                    ],
                    yaw: if sub_tick {
                        spline_angle_f32(y0, l.yaw, r.yaw, y3, alpha)
                    } else {
                        lerp_angle(l.yaw, r.yaw, alpha)
                    },
                    pitch: if sub_tick {
                        spline_clamped_f32(pt0, l.pitch, r.pitch, pt3, alpha, 90.0)
                    } else {
                        lerp_f32(l.pitch, r.pitch, alpha)
                    },
                    extra_i32: lerp_f32(l.extra_i32 as f32, r.extra_i32 as f32, alpha).round()
                        as i32,
                    extra_u16: if alpha > 0.5 { r.extra_u16 } else { l.extra_u16 },
                },
            );
        } else if alpha <= 0.5 {
            out.insert(l.id, *l);
        }
    }
    if alpha > 0.5 {
        for r in right {
            out.entry(r.id).or_insert(*r);
        }
    }
    out
}

fn interpolate_thrown_potions(
    left: &[(u32, [f64; 3], [f64; 3], u32)],
    right: &[(u32, [f64; 3], [f64; 3], u32)],
    alpha: f32,
) -> Vec<(u32, [f64; 3], u32)> {
    let a64 = f64::from(alpha);
    let mut right_map: FxHashMap<u32, ([f64; 3], u32)> = FxHashMap::default();
    for &(id, pos, _, age) in right {
        right_map.insert(id, (pos, age));
    }
    let mut out = Vec::with_capacity(left.len().max(right.len()));
    let mut seen = HashSet::new();
    for &(id, lpos, _, lage) in left {
        if let Some(&(rpos, rage)) = right_map.get(&id) {
            seen.insert(id);
            out.push((
                id,
                [
                    lerp_f64(lpos[0], rpos[0], a64),
                    lerp_f64(lpos[1], rpos[1], a64),
                    lerp_f64(lpos[2], rpos[2], a64),
                ],
                if alpha > 0.5 { rage } else { lage },
            ));
        } else if alpha <= 0.5 {
            seen.insert(id);
            out.push((id, lpos, lage));
        }
    }
    if alpha > 0.5 {
        for &(id, rpos, _, rage) in right {
            if !seen.contains(&id) {
                out.push((id, rpos, rage));
            }
        }
    }
    out
}

struct NeighborSplineData {
    player_pos: [f64; 3],
    player_yaw: f32,
    player_pitch: f32,
    mobs: Vec<MobPoseRecord>,
    items: Vec<EntityPoseRecord>,
    orbs: Vec<EntityPoseRecord>,
    tnts: Vec<EntityPoseRecord>,
    falling: Vec<EntityPoseRecord>,
    boats: Vec<EntityPoseRecord>,
    carts: Vec<EntityPoseRecord>,
    projectiles: Vec<EntityPoseRecord>,
    tridents: Vec<EntityPoseRecord>,
    rockets: Vec<EntityPoseRecord>,
}

pub fn apply_interpolated_poses_to_game(game: &mut Game<'_>, target_time: f64) {
    let target_bits = target_time.to_bits();
    if let Some((cached_dim, cached_bits, cached_alpha)) = LAST_APPLIED_PREVIEW_STATE.with(|c| c.get())
        && cached_dim == game.dim
        && cached_bits == target_bits
    {
        game.extras.frame_partial_ticks = Some((cached_alpha, cached_alpha));
        PREVIEW_CACHE_HITS.with(|c| c.set(c.get().saturating_add(1)));
        return;
    }

    let Some((
        left_frame,
        right_frame,
        alpha,
        left_particles,
        right_particles,
        left_mobs,
        right_mobs,
        prev_nb,
        next_nb,
    )) = with_scrub_ring(|ring| {
        let (p, l, r, n, a) = ring.find_frame_window(target_time)?;
        let lp = ring.resolve_particles(&l.particles);
        let rp = ring.resolve_particles(&r.particles);
        let lm = ring.resolve_mobs(&l.mobs);
        let rm = ring.resolve_mobs(&r.mobs);
        let sub_tick = a > 1e-4 && a < 1.0 - 1e-4 && l.game_time != r.game_time;
        let (pnb, nnb) = if sub_tick {
            (
                Some(NeighborSplineData {
                    player_pos: p.player_pos,
                    player_yaw: p.player_yaw,
                    player_pitch: p.player_pitch,
                    mobs: if p.game_time == l.game_time {
                        Vec::new()
                    } else {
                        ring.resolve_mobs(&p.mobs)
                    },
                    items: p.items.clone(),
                    orbs: p.orbs.clone(),
                    tnts: p.tnts.clone(),
                    falling: p.falling.clone(),
                    boats: p.boats.clone(),
                    carts: p.carts.clone(),
                    projectiles: p.projectiles.clone(),
                    tridents: p.tridents.clone(),
                    rockets: p.rockets.clone(),
                }),
                Some(NeighborSplineData {
                    player_pos: n.player_pos,
                    player_yaw: n.player_yaw,
                    player_pitch: n.player_pitch,
                    mobs: if n.game_time == r.game_time {
                        Vec::new()
                    } else {
                        ring.resolve_mobs(&n.mobs)
                    },
                    items: n.items.clone(),
                    orbs: n.orbs.clone(),
                    tnts: n.tnts.clone(),
                    falling: n.falling.clone(),
                    boats: n.boats.clone(),
                    carts: n.carts.clone(),
                    projectiles: n.projectiles.clone(),
                    tridents: n.tridents.clone(),
                    rockets: n.rockets.clone(),
                }),
            )
        } else {
            (None, None)
        };
        Some((l.clone(), r.clone(), a, lp, rp, lm, rm, pnb, nnb))
    })
    else {
        return;
    };

    let a64 = f64::from(alpha);
    let chosen_frame = if alpha > 0.5 {
        &right_frame
    } else {
        &left_frame
    };

    if chosen_frame.dim != game.dim {
        let (target_chunks, target_visual) = with_scrub_ring(|ring| {
            (
                ring.dim_snapshots.get(&chosen_frame.dim).cloned(),
                ring.dim_visuals.get(&chosen_frame.dim).cloned(),
            )
        });
        if let Some(chunks) = target_chunks {
            game.rreturn_switch_client_dim_and_chunks(
                chosen_frame.dim,
                target_visual.as_ref(),
                Some(chunks),
                Some(chosen_frame.player_pos),
                true,
            );
        }
    }

    game.extras.frame_partial_ticks = Some((alpha, alpha));

    let render_tick = left_frame.game_time;
    game.world.game_time = render_tick;
    game.texture_ticks = render_tick.max(0) as u64;
    let target_ms = (target_time * 50.0).round() as i64;
    game.visual_offset = target_ms.saturating_sub(game.base_visual_millis());

    game.world.day_time = if (right_frame.day_time - left_frame.day_time).abs() <= 24_000 {
        lerp_f64(left_frame.day_time as f64, right_frame.day_time as f64, a64).round() as i64
    } else {
        chosen_frame.day_time
    };

    let l_rain = left_frame.weather.rain_level.1;
    let r_rain = right_frame.weather.rain_level.1;
    let l_thunder = left_frame.weather.thunder_level.1;
    let r_thunder = right_frame.weather.thunder_level.1;
    game.world.weather = left_frame.weather;
    game.world.weather.rain_level = (l_rain, r_rain);
    game.world.weather.thunder_level = (l_thunder, r_thunder);

    game.border = (*chosen_frame.border).clone();
    game.boss_overlay = chosen_frame.boss_overlay.clone();
    game.sculk.darkness = (
        lerp_f32(left_frame.sculk_darkness.0, right_frame.sculk_darkness.0, alpha),
        lerp_f32(left_frame.sculk_darkness.1, right_frame.sculk_darkness.1, alpha),
    );
    game.flash = chosen_frame.flash;

    apply_interpolated_be_anims(game, &left_frame.be_anims, &right_frame.be_anims, alpha);

    let mut right_spawners = FxHashMap::default();
    for sp in &right_frame.spawner_spins {
        right_spawners.insert(sp.pos, *sp);
    }
    for lsp in &left_frame.spawner_spins {
        if let Some(BlockEntity::Spawner(sp)) =
            game.world
                .block_entities
                .get_mut(&(lsp.pos[0], lsp.pos[1], lsp.pos[2]))
        {
            sp.o_spin = lsp.spin;
            sp.spin = right_spawners
                .get(&lsp.pos)
                .map_or(lsp.spin, |rsp| rsp.spin);
            sp.client_delay = lsp.client_delay;
        }
    }

    apply_interpolated_moving_pistons(
        game,
        &left_frame.moving_pistons,
        &right_frame.moving_pistons,
        alpha,
    );

    let scrub_policy = resolve_local_client_policy(game, true);
    apply_client_visual_fx_preview(
        game,
        &left_frame.visual_fx,
        &right_frame.visual_fx,
        alpha,
        scrub_policy.player_motion,
        scrub_policy.player_potion_effects,
    );

    let (interp_p_pos, interp_p_yaw, interp_p_pitch) = if let (Some(pnb), Some(nnb)) =
        (&prev_nb, &next_nb)
    {
        (
            spline_pos3(
                pnb.player_pos,
                left_frame.player_pos,
                right_frame.player_pos,
                nnb.player_pos,
                a64,
                6.0,
            ),
            spline_angle_f32(
                pnb.player_yaw,
                left_frame.player_yaw,
                right_frame.player_yaw,
                nnb.player_yaw,
                alpha,
            ),
            spline_clamped_f32(
                pnb.player_pitch,
                left_frame.player_pitch,
                right_frame.player_pitch,
                nnb.player_pitch,
                alpha,
                90.0,
            ),
        )
    } else {
        (
            [
                lerp_f64(left_frame.player_pos[0], right_frame.player_pos[0], a64),
                lerp_f64(left_frame.player_pos[1], right_frame.player_pos[1], a64),
                lerp_f64(left_frame.player_pos[2], right_frame.player_pos[2], a64),
            ],
            lerp_angle(left_frame.player_yaw, right_frame.player_yaw, alpha),
            lerp_f32(left_frame.player_pitch, right_frame.player_pitch, alpha),
        )
    };

    let interp_fov = lerp_f32(left_frame.fov_modifier, right_frame.fov_modifier, alpha);
    if scrub_policy.player_motion && interp_fov > 0.05 {
        game.view.fov_modifier = interp_fov;
        game.view.old_fov_modifier = interp_fov;
    }

    let interp_walk = lerp_f32(
        left_frame.avatar_walk_dist,
        right_frame.avatar_walk_dist,
        alpha,
    );
    let interp_bob = lerp_f32(left_frame.avatar_bob, right_frame.avatar_bob, alpha);
    if scrub_policy.player_motion {
        game.avatar.walk_dist = interp_walk;
        game.avatar.walk_dist_o = interp_walk;
        game.avatar.bob = interp_bob;
        game.avatar.bob_o = interp_bob;
    }
    if scrub_policy.player_inventory {
        game.selected = chosen_frame.player_selected;
        game.inventory = (*chosen_frame.player_inventory).clone();
        game.armor = (*chosen_frame.player_armor).clone();
        game.offhand = (*chosen_frame.player_offhand).clone();
        game.rreturn_set_hand_visual_state(
            (*chosen_frame.visible_hands).clone(),
            chosen_frame.hands_replaced,
        );
    }
    if scrub_policy.player_ender_chest {
        game.ender_items = (*chosen_frame.ender_items).clone();
    }
    if scrub_policy.player_abilities {
        if chosen_frame.player_game_mode != game.mode_id() {
            game.set_mode_id(chosen_frame.player_game_mode);
        }
        game.previous_mode = chosen_frame
            .player_previous_game_mode
            .map(mode_from_id);
        game.acting_abilities = chosen_frame.player_acting_abilities;
    }
    if scrub_policy.player_experience {
        game.experience = chosen_frame.player_experience;
    }
    let ui_changed = LAST_PREVIEW_UI.with(|c| {
        let mut cur = c.borrow_mut();
        if let Some(prev) = cur.as_ref()
            && (Arc::ptr_eq(prev, &chosen_frame.ui) || **prev == *chosen_frame.ui)
        {
            false
        } else {
            *cur = Some(Arc::clone(&chosen_frame.ui));
            true
        }
    });
    if !chosen_frame.pointer_captured {
        let vc = if !left_frame.pointer_captured && !right_frame.pointer_captured {
            [
                lerp_f32(left_frame.cursor_pos[0], right_frame.cursor_pos[0], alpha),
                lerp_f32(left_frame.cursor_pos[1], right_frame.cursor_pos[1], alpha),
            ]
        } else {
            chosen_frame.cursor_pos
        };
        set_scrub_virtual_cursor(Some(vc));
    } else {
        set_scrub_virtual_cursor(None);
    }
    if ui_changed {
        if scrub_policy.player_inventory || scrub_policy.player_recipe_book || scrub_policy.player_abilities {
            apply_client_ui_exact(
                game,
                &chosen_frame.ui,
                scrub_policy.player_inventory,
                scrub_policy.player_recipe_book,
                true,
            );
        } else {
            apply_chat_history_from_snapshot(game, &chosen_frame.ui, false);
        }
    } else if scrub_policy.player_inventory {
        game.carried = (*chosen_frame.carried).clone();
        if chosen_frame.ui.craft_table.is_none()
            && chosen_frame.ui.craft_size < 3
            && chosen_frame.ui.station.is_none()
        {
            let need = chosen_frame.craft_grid.len();
            if game.craft_grid.len() < need {
                game.craft_grid.resize(need, None);
            }
            for (dst, src) in game.craft_grid.iter_mut().zip(chosen_frame.craft_grid.iter()) {
                *dst = src.clone();
            }
        }
    }
    if scrub_policy.player_inventory {
        game.inv_drag = chosen_frame.inv_drag.clone();
    } else {
        game.inv_drag = None;
    }
    if game.rreturn_camera_type() != chosen_frame.ui.perspective {
        game.rreturn_set_camera_type(chosen_frame.ui.perspective);
    }
    ensure_scrub_pointer_free(game);
    if scrub_policy.block_entities {
        if let Some(bes) = &chosen_frame.open_container_bes {
            let changed = LAST_PREVIEW_BES.with(|c| {
                let mut cur = c.borrow_mut();
                if cur.as_ref().is_some_and(|p| Arc::ptr_eq(p, bes)) {
                    false
                } else {
                    *cur = Some(Arc::clone(bes));
                    true
                }
            });
            if changed {
                for (pos, be) in bes.iter() {
                    game.world.block_entities.insert(*pos, be.clone());
                }
            }
        } else {
            LAST_PREVIEW_BES.with(|c| *c.borrow_mut() = None);
        }
    }
    if scrub_policy.player_motion {
        game.using = chosen_frame.player_using;
        game.use_duration = chosen_frame.player_use_duration;
    }

    ensure_preview_unloaded_chunks(game, chosen_frame.dim, interp_p_pos, left_frame.game_time);

    if let Some(p) = game.player.as_mut() {
        if scrub_policy.player_position {
            p.position.x = interp_p_pos[0];
            p.position.y = interp_p_pos[1];
            p.position.z = interp_p_pos[2];
            p.old_position = p.position;
            p.yaw = interp_p_yaw;
            p.head_yaw = interp_p_yaw;
            p.pitch = interp_p_pitch;
            p.teleported = true;
            p.teleported_delta = [false; 3];
            game.previous_position = p.position;
        }
        if scrub_policy.player_abilities {
            let (invuln, may_fly, spec, flying, fly_speed) = chosen_frame.player_abilities;
            p.invulnerable = invuln;
            p.may_fly = may_fly;
            p.spectator = spec;
            p.flying = flying;
            p.flying_speed = fly_speed;
        }
        if scrub_policy.player_motion {
            p.velocity = Default::default();
            p.sprinting = chosen_frame.player_sprinting;
            p.local_crouching = chosen_frame.player_sneaking;
            p.fall_flying = chosen_frame.player_fall_flying;
            p.fire_ticks = chosen_frame.player_fire_ticks;
        }
        if scrub_policy.player_health {
            p.air = chosen_frame.player_air;
            p.ticks_frozen = chosen_frame.player_ticks_frozen;
            let _ = p.set_health(chosen_frame.player_health.max(0.0), false);
            let _ = p.internal_set_absorption(chosen_frame.player_absorption);
            p.health.hurt_animation_time = chosen_frame.player_hurt_time;
            p.health.hurt_dir = chosen_frame.player_hurt_dir;
        }
        if scrub_policy.player_hunger {
            p.health.food.food = chosen_frame.player_food;
        }
    }
    if scrub_policy.player_position {
        game.yaw = interp_p_yaw;
        game.pitch = interp_p_pitch;
        game.snap_player_model_pitch();
    }

    let mut prev_mobs_by_id: FxHashMap<u32, &MobPoseRecord> = FxHashMap::default();
    if let Some(pnb) = &prev_nb {
        for m in &pnb.mobs {
            prev_mobs_by_id.insert(m.id, m);
        }
    }
    let mut next_mobs_by_id: FxHashMap<u32, &MobPoseRecord> = FxHashMap::default();
    if let Some(nnb) = &next_nb {
        for m in &nnb.mobs {
            next_mobs_by_id.insert(m.id, m);
        }
    }
    let mut right_mobs_by_id: FxHashMap<u32, &MobPoseRecord> = FxHashMap::default();
    for m in &right_mobs {
        right_mobs_by_id.insert(m.id, m);
    }

    let mut interpolated_mobs: FxHashMap<u32, InterpolatedMobPose> = FxHashMap::default();
    for left_mob in &left_mobs {
        if let Some(right_mob) = right_mobs_by_id.get(&left_mob.id) {
            interpolated_mobs.insert(
                left_mob.id,
                interpolate_mob_pose_spline(
                    prev_mobs_by_id.get(&left_mob.id).copied(),
                    left_mob,
                    right_mob,
                    next_mobs_by_id.get(&left_mob.id).copied(),
                    alpha,
                ),
            );
        } else if alpha <= 0.5 {
            interpolated_mobs.insert(left_mob.id, interpolated_pose_from_record(left_mob));
        }
    }
    if alpha > 0.5 {
        for rm in &right_mobs {
            interpolated_mobs
                .entry(rm.id)
                .or_insert_with(|| interpolated_pose_from_record(rm));
        }
    }

    with_scrub_ring(|ring| {
        for (id, pose) in interpolated_mobs.iter_mut() {
            if let Some(lm) = left_mobs.iter().find(|m| m.id == *id)
                && let Some(rm) = right_mobs_by_id.get(id)
                && lm.template_idx != rm.template_idx
                && let (Some(lt), Some(rt)) = (
                    ring.entity_pool.get_mob_template(lm.template_idx),
                    ring.entity_pool.get_mob_template(rm.template_idx),
                )
                && !Arc::ptr_eq(&lt.kind, &rt.kind)
                && lt.kind.id != rt.kind.id
            {
                *pose = interpolated_pose_from_record(if alpha > 0.5 { rm } else { lm });
            }
        }

        let mut mobs_structure_changed = false;
        let mut present_mobs = HashSet::new();
        game.mobs.retain_mut(|live_mob| {
            let Some(pose) = interpolated_mobs.get(&live_mob.id) else {
                mobs_structure_changed = true;
                return false;
            };
            let Some(tpl) = ring.entity_pool.get_mob_template(pose.template_idx) else {
                mobs_structure_changed = true;
                return false;
            };
            if live_mob.removed
                || (!Arc::ptr_eq(&live_mob.kind, &tpl.kind) && live_mob.kind.id != tpl.kind.id)
            {
                mobs_structure_changed = true;
                return false;
            }
            present_mobs.insert(live_mob.id);
            sync_mob_appearance_from_template(live_mob, tpl);
            apply_mob_pose(live_mob, pose);
            true
        });
        for (&id, pose) in &interpolated_mobs {
            if !present_mobs.contains(&id)
                && let Some(tpl) = ring.entity_pool.get_mob_template(pose.template_idx)
            {
                let mut resurrected = tpl.clone();
                resurrected.removed = false;
                apply_mob_pose(&mut resurrected, pose);
                game.mobs.push(resurrected);
                mobs_structure_changed = true;
            }
        }
        if mobs_structure_changed {
            game.mob_index = Default::default();
        }
    });

    if scrub_policy.entities_presence {
        apply_mob_visuals_from_continuity(
            game,
            left_frame.game_time,
            right_frame.game_time,
            alpha,
            chosen_frame.dim,
            false,
        );
    }

    let empty_ents: &[EntityPoseRecord] = &[];
    let interp_items = interpolate_entity_poses_spline(
        prev_nb.as_ref().map_or(empty_ents, |p| &p.items),
        &left_frame.items,
        &right_frame.items,
        next_nb.as_ref().map_or(empty_ents, |n| &n.items),
        alpha,
    );
    let mut present_items = HashSet::new();
    game.dropped.retain_mut(|item| {
        if let Some(pose) = interp_items.get(&item.id) {
            present_items.insert(item.id);
            item.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
            item.previous = item.position;
            item.velocity = Vec3::ZERO;
            item.ticks = pose.extra_i32.max(0) as u32;
            if pose.extra_u16 > 0 {
                item.stack.count = u32::from(pose.extra_u16);
            }
            true
        } else {
            false
        }
    });
    with_scrub_ring(|ring| {
        for (&id, pose) in &interp_items {
            if !present_items.contains(&id)
                && let Some(template) = ring.entity_pool.dropped.get(&id)
            {
                let mut d = template.clone();
                d.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
                d.previous = d.position;
                d.velocity = Vec3::ZERO;
                d.ticks = pose.extra_i32.max(0) as u32;
                if pose.extra_u16 > 0 {
                    d.stack.count = u32::from(pose.extra_u16);
                }
                game.dropped.push(d);
            }
        }
    });

    let interp_orbs = interpolate_entity_poses_spline(
        prev_nb.as_ref().map_or(empty_ents, |p| &p.orbs),
        &left_frame.orbs,
        &right_frame.orbs,
        next_nb.as_ref().map_or(empty_ents, |n| &n.orbs),
        alpha,
    );
    let mut present_orbs = HashSet::new();
    game.orbs.retain_mut(|orb| {
        if let Some(pose) = interp_orbs.get(&orb.id) {
            present_orbs.insert(orb.id);
            orb.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
            orb.previous = orb.position;
            orb.velocity = Vec3::ZERO;
            orb.ticks = pose.extra_i32.max(0) as u32;
            if pose.extra_u16 > 0 {
                orb.value = i32::from(pose.extra_u16);
            }
            true
        } else {
            false
        }
    });
    with_scrub_ring(|ring| {
        for (&id, pose) in &interp_orbs {
            if !present_orbs.contains(&id)
                && let Some(template) = ring.entity_pool.orbs.get(&id)
            {
                let mut o = template.clone();
                o.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
                o.previous = o.position;
                o.velocity = Vec3::ZERO;
                o.ticks = pose.extra_i32.max(0) as u32;
                if pose.extra_u16 > 0 {
                    o.value = i32::from(pose.extra_u16);
                }
                game.orbs.push(o);
            }
        }
    });

    let interp_tnts = interpolate_entity_poses_spline(
        prev_nb.as_ref().map_or(empty_ents, |p| &p.tnts),
        &left_frame.tnts,
        &right_frame.tnts,
        next_nb.as_ref().map_or(empty_ents, |n| &n.tnts),
        alpha,
    );
    let mut present_tnts = HashSet::new();
    game.tnts.retain_mut(|tnt| {
        if let Some(pose) = interp_tnts.get(&tnt.id) {
            present_tnts.insert(tnt.id);
            tnt.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
            tnt.previous = tnt.position;
            tnt.velocity = Vec3::ZERO;
            tnt.fuse = pose.extra_i32;
            true
        } else {
            false
        }
    });
    with_scrub_ring(|ring| {
        for (&id, pose) in &interp_tnts {
            if !present_tnts.contains(&id)
                && let Some(template) = ring.entity_pool.tnts.get(&id)
            {
                let mut t = template.clone();
                t.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
                t.previous = t.position;
                t.velocity = Vec3::ZERO;
                t.fuse = pose.extra_i32;
                game.tnts.push(t);
            }
        }
    });

    let interp_falling = interpolate_entity_poses_spline(
        prev_nb.as_ref().map_or(empty_ents, |p| &p.falling),
        &left_frame.falling,
        &right_frame.falling,
        next_nb.as_ref().map_or(empty_ents, |n| &n.falling),
        alpha,
    );
    let mut present_falling = HashSet::new();
    game.falling.retain(|f| interp_falling.contains_key(&f.id));
    game.falling.for_each_mut(|f| {
        if let Some(pose) = interp_falling.get(&f.id) {
            present_falling.insert(f.id);
            f.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
            f.previous = f.position;
            f.velocity = Vec3::ZERO;
            f.age = pose.extra_i32;
        }
    });
    with_scrub_ring(|ring| {
        for (&id, pose) in &interp_falling {
            if !present_falling.contains(&id)
                && let Some(template) = ring.entity_pool.falling.get(&id)
            {
                let mut f = template.clone();
                f.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
                f.previous = f.position;
                f.velocity = Vec3::ZERO;
                f.age = pose.extra_i32;
                game.falling.push(f);
            }
        }
    });

    let interp_boats = interpolate_entity_poses_spline(
        prev_nb.as_ref().map_or(empty_ents, |p| &p.boats),
        &left_frame.boats,
        &right_frame.boats,
        next_nb.as_ref().map_or(empty_ents, |n| &n.boats),
        alpha,
    );
    let mut present_boats = HashSet::new();
    game.boats.retain(|b| interp_boats.contains_key(&b.id));
    game.boats.for_each_mut(|b| {
        if let Some(pose) = interp_boats.get(&b.id) {
            present_boats.insert(b.id);
            b.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
            b.previous = b.position;
            b.velocity = Vec3::ZERO;
            b.yaw = pose.yaw;
            b.previous_yaw = pose.yaw;
            b.hurt_time = pose.extra_i32;
        }
    });
    with_scrub_ring(|ring| {
        for (&id, pose) in &interp_boats {
            if !present_boats.contains(&id)
                && let Some(template) = ring.entity_pool.boats.get(&id)
            {
                let mut b = template.clone();
                b.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
                b.previous = b.position;
                b.velocity = Vec3::ZERO;
                b.yaw = pose.yaw;
                b.previous_yaw = pose.yaw;
                b.hurt_time = pose.extra_i32;
                game.boats.push(b);
            }
        }
    });

    let interp_carts = interpolate_entity_poses_spline(
        prev_nb.as_ref().map_or(empty_ents, |p| &p.carts),
        &left_frame.carts,
        &right_frame.carts,
        next_nb.as_ref().map_or(empty_ents, |n| &n.carts),
        alpha,
    );
    let mut present_carts = HashSet::new();
    game.carts.retain(|c| interp_carts.contains_key(&c.id));
    game.carts.for_each_mut(|c| {
        if let Some(pose) = interp_carts.get(&c.id) {
            present_carts.insert(c.id);
            c.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
            c.previous = c.position;
            c.velocity = Vec3::ZERO;
            c.yaw = pose.yaw;
            c.previous_yaw = pose.yaw;
            c.pitch = pose.pitch;
            c.previous_pitch = pose.pitch;
            c.hurt_time = pose.extra_i32;
        }
    });
    with_scrub_ring(|ring| {
        for (&id, pose) in &interp_carts {
            if !present_carts.contains(&id)
                && let Some(template) = ring.entity_pool.carts.get(&id)
            {
                let mut c = template.clone();
                c.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
                c.previous = c.position;
                c.velocity = Vec3::ZERO;
                c.yaw = pose.yaw;
                c.previous_yaw = pose.yaw;
                c.pitch = pose.pitch;
                c.previous_pitch = pose.pitch;
                c.hurt_time = pose.extra_i32;
                game.carts.push(c);
            }
        }
    });

    let interp_proj = interpolate_entity_poses_spline(
        prev_nb.as_ref().map_or(empty_ents, |p| &p.projectiles),
        &left_frame.projectiles,
        &right_frame.projectiles,
        next_nb.as_ref().map_or(empty_ents, |n| &n.projectiles),
        alpha,
    );
    let mut present_proj = HashSet::new();
    game.creatures
        .projectiles
        .retain(|p| interp_proj.contains_key(&p.id));
    game.creatures.projectiles.for_each_mut(|p| {
        if let Some(pose) = interp_proj.get(&p.id) {
            present_proj.insert(p.id);
            p.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
            p.previous = p.position;
            p.velocity = Vec3::ZERO;
            p.yaw = pose.yaw;
            p.previous_yaw = pose.yaw;
            p.pitch = pose.pitch;
            p.previous_pitch = pose.pitch;
            p.age = pose.extra_i32.max(0) as u32;
        }
    });
    with_scrub_ring(|ring| {
        for (&id, pose) in &interp_proj {
            if !present_proj.contains(&id)
                && let Some(template) = ring.entity_pool.projectiles.get(&id)
            {
                let mut p = template.clone();
                p.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
                p.previous = p.position;
                p.velocity = Vec3::ZERO;
                p.yaw = pose.yaw;
                p.previous_yaw = pose.yaw;
                p.pitch = pose.pitch;
                p.previous_pitch = pose.pitch;
                p.age = pose.extra_i32.max(0) as u32;
                game.creatures.projectiles.push(p);
            }
        }
    });

    let interp_tridents = interpolate_entity_poses_spline(
        prev_nb.as_ref().map_or(empty_ents, |p| &p.tridents),
        &left_frame.tridents,
        &right_frame.tridents,
        next_nb.as_ref().map_or(empty_ents, |n| &n.tridents),
        alpha,
    );
    let mut present_tridents = HashSet::new();
    game.tridents.retain_mut(|tr| {
        if let Some(pose) = interp_tridents.get(&tr.id) {
            present_tridents.insert(tr.id);
            tr.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
            tr.previous = tr.position;
            tr.velocity = Vec3::ZERO;
            tr.yaw = pose.yaw;
            tr.pitch = pose.pitch;
            tr.in_ground_time = pose.extra_i32;
            true
        } else {
            false
        }
    });
    if present_tridents.len() < interp_tridents.len() {
        let registry = game.pack.assets.registry;
        with_scrub_ring(|ring| {
            for (&id, pose) in &interp_tridents {
                if !present_tridents.contains(&id)
                    && let Some(ts) = ring.entity_pool.tridents.get(&id)
                    && let Some(n) = horizon_client::entity_nbt::trident_from_nbt(&ts.nbt)
                {
                    let mut tr =
                        horizon_gameplay::trident::ThrownTrident::from_nbt(n, &ts.nbt, registry);
                    tr.id = id;
                    tr.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
                    tr.previous = tr.position;
                    tr.velocity = Vec3::ZERO;
                    tr.yaw = pose.yaw;
                    tr.pitch = pose.pitch;
                    tr.in_ground_time = pose.extra_i32;
                    game.tridents.push(tr);
                }
            }
        });
    }

    let interp_rockets = interpolate_entity_poses_spline(
        prev_nb.as_ref().map_or(empty_ents, |p| &p.rockets),
        &left_frame.rockets,
        &right_frame.rockets,
        next_nb.as_ref().map_or(empty_ents, |n| &n.rockets),
        alpha,
    );
    let mut present_rockets = HashSet::new();
    game.rockets.retain_mut(|r| {
        if let Some(pose) = interp_rockets.get(&r.id) {
            present_rockets.insert(r.id);
            r.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
            r.previous = r.position;
            r.velocity = Vec3::ZERO;
            r.rotation = [pose.yaw, pose.pitch];
            r.life = pose.extra_i32;
            true
        } else {
            false
        }
    });
    if present_rockets.len() < interp_rockets.len() {
        with_scrub_ring(|ring| {
            for (&id, pose) in &interp_rockets {
                if !present_rockets.contains(&id)
                    && let Some(rs) = ring.entity_pool.rockets.get(&id)
                    && let Some(rn) =
                        horizon_client::entity_nbt::firework_rocket_from_nbt(&rs.nbt, None)
                {
                    let mut r = horizon_gameplay::fireworks::Rocket::from_nbt(rn);
                    r.id = id;
                    r.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
                    r.previous = r.position;
                    r.velocity = Vec3::ZERO;
                    r.rotation = [pose.yaw, pose.pitch];
                    r.life = pose.extra_i32;
                    game.rockets.push(r);
                }
            }
        });
    }

    let interp_crystals = interpolate_entity_poses_spline(
        empty_ents,
        &left_frame.crystals,
        &right_frame.crystals,
        empty_ents,
        alpha,
    );
    let mut present_crystals = HashSet::new();
    game.crystals.retain_mut(|c| {
        if let Some(pose) = interp_crystals.get(&c.id) {
            present_crystals.insert(c.id);
            c.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
            true
        } else {
            false
        }
    });
    with_scrub_ring(|ring| {
        for (&id, pose) in &interp_crystals {
            if !present_crystals.contains(&id)
                && let Some(template) = ring.entity_pool.crystals.get(&id)
            {
                let mut c = template.clone();
                c.position = Vec3::new(pose.pos[0], pose.pos[1], pose.pos[2]);
                game.crystals.push(c);
            }
        }
    });

    let cur_ptrs = (
        Arc::as_ptr(&chosen_frame.paintings) as usize,
        Arc::as_ptr(&chosen_frame.item_frames) as usize,
        Arc::as_ptr(&chosen_frame.cushions) as usize,
        Arc::as_ptr(&chosen_frame.others) as usize,
    );
    let prev_ptrs = LAST_STATIC_ENT_PTRS.with(|c| c.get());
    if cur_ptrs.0 != prev_ptrs.0 {
        game.paintings.clear();
        for p in chosen_frame.paintings.iter() {
            game.paintings.push(p.clone());
        }
    }
    if cur_ptrs.1 != prev_ptrs.1 {
        game.item_frames.clear();
        for f in chosen_frame.item_frames.iter() {
            game.item_frames.push(f.clone());
        }
    }

    apply_interpolated_armor_stands(
        game,
        &left_frame.armor_stands,
        &right_frame.armor_stands,
        alpha,
    );

    if cur_ptrs.2 != prev_ptrs.2 {
        game.cushions.clear();
        for c in chosen_frame.cushions.iter() {
            game.cushions.push(c.clone());
        }
    }
    if cur_ptrs.3 != prev_ptrs.3 {
        game.others.clear();
        for o in chosen_frame.others.iter() {
            game.others.push(o.clone());
        }
    }
    LAST_STATIC_ENT_PTRS.with(|c| c.set(cur_ptrs));

    apply_interpolated_dragon_preview(
        game,
        left_frame.dragon.as_ref(),
        right_frame.dragon.as_ref(),
        alpha,
    );
    apply_interpolated_breath_and_fangs(
        game,
        &left_frame.breath_clouds,
        &right_frame.breath_clouds,
        &left_frame.fangs,
        &right_frame.fangs,
        alpha,
    );

    let potion_poses = interpolate_thrown_potions(
        &left_frame.thrown_potions,
        &right_frame.thrown_potions,
        alpha,
    );
    with_scrub_ring(|ring| {
        game.potions
            .rreturn_apply_thrown_preview(&ring.entity_pool.thrown_potions, &potion_poses);
    });

    match (&left_frame.hook, &right_frame.hook) {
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
    for bp in &chosen_frame.break_progress {
        game.destroying
            .insert(bp.breaker, (bp.pos, bp.stage, left_frame.game_time));
    }

    let handled_hand = apply_hand_continuity_to_preview(
        game,
        left_frame.game_time,
        right_frame.game_time,
        alpha,
        scrub_policy.player_inventory,
        scrub_policy.player_motion,
    );
    if !handled_hand && scrub_policy.player_motion {
        let chosen_swing = &chosen_frame.arm_swing;
        if chosen_swing.swinging {
            let anim = lerp_f32(
                left_frame.arm_swing.animation,
                right_frame.arm_swing.animation,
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
            left_frame.arm_swing.height_main,
            right_frame.arm_swing.height_main,
            alpha,
        );
        game.heights.old_main = game.heights.main;
        game.heights.off = lerp_f32(
            left_frame.arm_swing.height_off,
            right_frame.arm_swing.height_off,
            alpha,
        );
        game.heights.old_off = game.heights.off;
    }

    if !apply_particle_continuity_to_game(
        game,
        left_frame.game_time,
        right_frame.game_time,
        alpha,
        chosen_frame.dim,
        target_time.to_bits(),
        false,
    ) {
        let interpolated_particles =
            interpolate_lossless_particles(&left_particles, &right_particles, alpha);
        game.particles.clear();
        for p in interpolated_particles {
            game.particles.push(p);
        }
        for _ in 0..chosen_frame.elder_guardians.len() {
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
    } else {
        for _ in 0..chosen_frame.elder_guardians.len() {
            game.particles.elder_guardian();
        }
    }
    LAST_APPLIED_PREVIEW_STATE.with(|c| c.set(Some((game.dim, target_bits, alpha))));
}

fn apply_mob_pose(live_mob: &mut super::super::Mob, pose: &InterpolatedMobPose) {
    live_mob.position.x = pose.pos[0];
    live_mob.position.y = pose.pos[1];
    live_mob.position.z = pose.pos[2];
    live_mob.previous.x = pose.pos[0];
    live_mob.previous.y = pose.pos[1];
    live_mob.previous.z = pose.pos[2];
    live_mob.velocity = Default::default();
    live_mob.extra.previous_velocity = Default::default();

    live_mob.yaw = pose.yaw;
    live_mob.previous_yaw = pose.yaw;

    live_mob.body_yaw = pose.body_yaw;
    live_mob.previous_body_yaw = pose.body_yaw;

    live_mob.head_yaw = pose.head_yaw;
    live_mob.previous_head_yaw = pose.head_yaw;

    live_mob.head_pitch = pose.head_pitch;
    live_mob.previous_head_pitch = pose.head_pitch;

    live_mob.limb_position = pose.limb_position;
    live_mob.limb_speed = pose.limb_speed;
    live_mob.previous_limb_speed = pose.limb_speed;

    live_mob.previous_swell = pose.prev_swell;
    live_mob.swell = pose.swell.round() as i32;

    live_mob.anim.attack_anim = pose.attack_anim;
    live_mob.anim.attack_anim_o = pose.attack_anim;

    live_mob.removed = false;
    live_mob.health = if pose.alive {
        pose.health.max(0.01)
    } else {
        0.0
    };
    live_mob.hurt_time = pose.hurt_time;
    live_mob.death_time = if pose.alive { 0 } else { pose.death_time };
    live_mob.invisible = pose.invisible;
    live_mob.glowing = pose.glowing;
    live_mob.fire_ticks = pose.fire_ticks;
    live_mob.extra.sheared = pose.sheared;
    live_mob.extra.color = pose.color;
    live_mob.extra.size = pose.size;
    if !matches!(
        live_mob.extra.profession,
        horizon_client::mobs::villager::ProfessionState::Registered { .. }
            | horizon_client::mobs::villager::ProfessionState::Unresolved(_)
    ) {
        live_mob.extra.profession =
            horizon_client::mobs::villager::ProfessionState::from_index(pose.profession);
    }
    live_mob.extra.villager_level = pose.villager_level;
    live_mob.extra.variant = pose.variant;
    live_mob.extra.variant2 = pose.variant2;
    live_mob.extra.variant3 = pose.variant3;
    live_mob.extra.age = pose.age;
    live_mob.extra.sitting = pose.sitting;
    live_mob.extra.sitting_pose = pose.sitting_pose;
    live_mob.extra.charged = pose.charged;
}

pub fn interpolate_lossless_particles(
    left_states: &[ParticleTickState],
    right_states: &[ParticleTickState],
    alpha: f32,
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
                let pos = [
                    lerp_f64(l.pos[0], r.pos[0], a64),
                    lerp_f64(l.pos[1], r.pos[1], a64),
                    lerp_f64(l.pos[2], r.pos[2], a64),
                ];
                p.position = pos;
                p.previous = pos;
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
            } else {
                let pos = [
                    l.pos[0] + l.vel[0] * a64,
                    l.pos[1] + l.vel[1] * a64,
                    l.pos[2] + l.vel[2] * a64,
                ];
                p.position = pos;
                p.previous = pos;
                p.velocity = l.vel;
                p.size = l.size;
                p.rgba = [
                    l.rgba[0],
                    l.rgba[1],
                    l.rgba[2],
                    (l.rgba[3] * (1.0 - alpha)).clamp(0.0, 1.0),
                ];
                p.age = l.age;
                if p.rgba[3] > 0.01 {
                    out.push(p);
                }
            }
        }

        for r in right_states {
            if seen.contains(&r.id) {
                continue;
            }
            let Some(template) = ring.particle_templates.get(r.template_id as usize) else {
                continue;
            };
            let mut p = template.clone();
            let back = 1.0 - a64;
            let pos = [
                r.pos[0] - r.vel[0] * back,
                r.pos[1] - r.vel[1] * back,
                r.pos[2] - r.vel[2] * back,
            ];
            p.position = pos;
            p.previous = pos;
            p.velocity = r.vel;
            p.size = r.size;
            p.rgba = [
                r.rgba[0],
                r.rgba[1],
                r.rgba[2],
                (r.rgba[3] * alpha).clamp(0.0, 1.0),
            ];
            p.age = r.age;
            if p.rgba[3] > 0.01 {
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
    with_scrub_ring(|ring| {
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
                for frame in ring.frames.iter().rev() {
                    if frame.game_time <= target_tick {
                        break;
                    }
                    if frame.game_time <= unload_tick && frame.dim == dim {
                        for swap in frame.section_swaps.iter().rev() {
                            if swap.cx == cx && swap.cz == cz && swap.s_idx < chunk.sections.len() {
                                let mut values = [0u32; 4096];
                                swap.old_section.unpack(&mut values);
                                chunk.replace_blocks(swap.s_idx, &values);
                                chunk.sections[swap.s_idx] = Arc::clone(&swap.old_section);
                            }
                        }
                        for b in frame.biome_deltas.iter().rev() {
                            if b.cx == cx && b.cz == cz && b.s_idx < chunk.sections.len() {
                                Arc::make_mut(&mut chunk.sections[b.s_idx]).biomes =
                                    b.old_section.biomes.clone();
                            }
                        }
                        for l in frame.light_deltas.iter().rev() {
                            if l.cx == cx && l.cz == cz && l.s_idx < chunk.sections.len() {
                                Arc::make_mut(&mut chunk.sections[l.s_idx]).light =
                                    l.old_section.light.clone();
                            }
                        }
                        for d in frame.block_deltas.iter().rev() {
                            if (d.x >> 4) == cx && (d.z >> 4) == cz && d.y >= min_y {
                                chunk.set(d.x & 15, d.y, d.z & 15, d.old_state);
                            }
                        }
                    }
                }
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
    let mut biome_swaps: FxHashMap<(i32, i32, usize), Arc<horizon_client::chunk::Section>> =
        FxHashMap::default();
    let mut light_swaps: FxHashMap<(i32, i32, usize), Arc<horizon_client::chunk::Section>> =
        FxHashMap::default();

    with_scrub_ring(|ring| {
        if ring.frames.is_empty() {
            return;
        }
        if is_backward {
            for frame in ring.frames.iter().rev() {
                if frame.game_time <= to_tick {
                    break;
                }
                if frame.game_time <= from_tick && frame.dim == current_dim {
                    for swap in frame.section_swaps.iter().rev() {
                        let key = (swap.cx, swap.cz, swap.s_idx);
                        section_swaps.insert(key, Arc::clone(&swap.old_section));
                        swap_ticks.insert(key, frame.game_time);
                    }
                    for b in frame.biome_deltas.iter().rev() {
                        biome_swaps.insert((b.cx, b.cz, b.s_idx), Arc::clone(&b.old_section));
                    }
                    for l in frame.light_deltas.iter().rev() {
                        light_swaps.insert((l.cx, l.cz, l.s_idx), Arc::clone(&l.old_section));
                    }
                    for delta in frame.block_deltas.iter().rev() {
                        coalesced_blocks.insert(
                            (delta.x, delta.y, delta.z),
                            (delta.old_state, frame.game_time),
                        );
                    }
                }
            }
        } else {
            for frame in ring.frames.iter() {
                if frame.game_time > to_tick {
                    break;
                }
                if frame.game_time > from_tick && frame.dim == current_dim {
                    for swap in frame.section_swaps.iter() {
                        let key = (swap.cx, swap.cz, swap.s_idx);
                        section_swaps.insert(key, Arc::clone(&swap.new_section));
                        swap_ticks.insert(key, frame.game_time);
                    }
                    for b in frame.biome_deltas.iter() {
                        biome_swaps.insert((b.cx, b.cz, b.s_idx), Arc::clone(&b.new_section));
                    }
                    for l in frame.light_deltas.iter() {
                        light_swaps.insert((l.cx, l.cz, l.s_idx), Arc::clone(&l.new_section));
                    }
                    for delta in frame.block_deltas.iter() {
                        coalesced_blocks.insert(
                            (delta.x, delta.y, delta.z),
                            (delta.new_state, frame.game_time),
                        );
                    }
                }
            }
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
        for ((cx, cz, s_idx), target_sec) in biome_swaps {
            if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)).cloned() {
                let mut chunk = (*live_chunk).clone();
                if let Some(sec_arc) = chunk.sections.get_mut(s_idx) {
                    Arc::make_mut(sec_arc).biomes = target_sec.biomes.clone();
                }
                game.world.chunks.insert((cx, cz), Arc::new(chunk));
                mark_section_dirty_3x3(game, cx, s_idx, cz);
                any_world_change = true;
            }
        }
        game.world.revision = game.world.revision.wrapping_add(1);
    }

    if !light_swaps.is_empty() {
        for ((cx, cz, s_idx), target_sec) in light_swaps {
            if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)).cloned() {
                let mut chunk = (*live_chunk).clone();
                let mut changed = false;
                if let Some(sec_arc) = chunk.sections.get_mut(s_idx)
                    && !sec_arc.light.same_as(&target_sec.light)
                {
                    Arc::make_mut(sec_arc).light = target_sec.light.clone();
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

    if any_world_change {
        let cam_block = game
            .player
            .as_ref()
            .map(|p| {
                [
                    p.position.x.floor() as i32,
                    p.position.y.floor() as i32,
                    p.position.z.floor() as i32,
                ]
            })
            .unwrap_or([0, 64, 0]);
        game.world.mark_nearby_dirty_immediate(cam_block, 768.0, 256);
    }
}