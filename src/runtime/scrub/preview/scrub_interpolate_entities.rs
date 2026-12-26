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

pub fn apply_interpolated_mobile_entities(
    game: &mut Game<'_>,
    left_frame: &TickHistoryFrame,
    right_frame: &TickHistoryFrame,
    chosen_frame: &TickHistoryFrame,
    left_mobs: &[MobPoseRecord],
    right_mobs: &[MobPoseRecord],
    prev_nb: Option<&NeighborSplineData>,
    next_nb: Option<&NeighborSplineData>,
    alpha: f32,
    target_time: f64,
    entities_presence: bool,
) {
    let a64 = f64::from(alpha);
    let mut prev_mobs_by_id: FxHashMap<u32, &MobPoseRecord> = FxHashMap::default();
    if let Some(pnb) = prev_nb {
        for m in &pnb.mobs {
            prev_mobs_by_id.insert(m.id, m);
        }
    }
    let mut next_mobs_by_id: FxHashMap<u32, &MobPoseRecord> = FxHashMap::default();
    if let Some(nnb) = next_nb {
        for m in &nnb.mobs {
            next_mobs_by_id.insert(m.id, m);
        }
    }
    let mut right_mobs_by_id: FxHashMap<u32, &MobPoseRecord> = FxHashMap::default();
    for m in right_mobs {
        right_mobs_by_id.insert(m.id, m);
    }

    let mut interpolated_mobs: FxHashMap<u32, InterpolatedMobPose> = FxHashMap::default();
    for left_mob in left_mobs {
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
        for rm in right_mobs {
            interpolated_mobs
                .entry(rm.id)
                .or_insert_with(|| interpolated_pose_from_record(rm));
        }
    }

    with_scrub_ring_mut(|ring| {
        for lm in left_mobs {
            let _ = ring.entity_pool.resolve_mob_template(lm.template_idx, game);
        }
        for rm in right_mobs {
            let _ = ring.entity_pool.resolve_mob_template(rm.template_idx, game);
        }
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
                resurrected.id = id;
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

    if entities_presence {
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
    let rel_ticks = Some((left_frame.game_time, right_frame.game_time));
    let p_dyn = prev_nb.and_then(|p| p.dyn_entities.as_deref());
    let n_dyn = next_nb.and_then(|n| n.dyn_entities.as_deref());
    let interp_items = interpolate_entity_poses_spline(
        p_dyn.map_or(empty_ents, |p| &p.items),
        left_frame.items(),
        right_frame.items(),
        n_dyn.map_or(empty_ents, |n| &n.items),
        alpha,
        rel_ticks,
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
    game.dropped_index = Default::default();

    let interp_orbs = interpolate_entity_poses_spline(
        p_dyn.map_or(empty_ents, |p| &p.orbs),
        left_frame.orbs(),
        right_frame.orbs(),
        n_dyn.map_or(empty_ents, |n| &n.orbs),
        alpha,
        rel_ticks,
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
    game.orb_index = Default::default();

    let interp_tnts = interpolate_entity_poses_spline(
        p_dyn.map_or(empty_ents, |p| &p.tnts),
        left_frame.tnts(),
        right_frame.tnts(),
        n_dyn.map_or(empty_ents, |n| &n.tnts),
        alpha,
        None,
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
    game.tnt_index = Default::default();

    let interp_falling = interpolate_entity_poses_spline(
        p_dyn.map_or(empty_ents, |p| &p.falling),
        left_frame.falling(),
        right_frame.falling(),
        n_dyn.map_or(empty_ents, |n| &n.falling),
        alpha,
        None,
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
                game.falling.push(Box::new(f));
            }
        }
    });
    game.falling_index = Default::default();

    let interp_boats = interpolate_entity_poses_spline(
        p_dyn.map_or(empty_ents, |p| &p.boats),
        left_frame.boats(),
        right_frame.boats(),
        n_dyn.map_or(empty_ents, |n| &n.boats),
        alpha,
        None,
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
        p_dyn.map_or(empty_ents, |p| &p.carts),
        left_frame.carts(),
        right_frame.carts(),
        n_dyn.map_or(empty_ents, |n| &n.carts),
        alpha,
        None,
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
        p_dyn.map_or(empty_ents, |p| &p.projectiles),
        left_frame.projectiles(),
        right_frame.projectiles(),
        n_dyn.map_or(empty_ents, |n| &n.projectiles),
        alpha,
        None,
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
        p_dyn.map_or(empty_ents, |p| &p.tridents),
        left_frame.tridents(),
        right_frame.tridents(),
        n_dyn.map_or(empty_ents, |n| &n.tridents),
        alpha,
        rel_ticks,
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
        p_dyn.map_or(empty_ents, |p| &p.rockets),
        left_frame.rockets(),
        right_frame.rockets(),
        n_dyn.map_or(empty_ents, |n| &n.rockets),
        alpha,
        None,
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
        left_frame.crystals(),
        right_frame.crystals(),
        empty_ents,
        alpha,
        None,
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

}
