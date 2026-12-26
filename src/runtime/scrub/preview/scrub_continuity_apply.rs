use super::super::{Dim, Game, Mob};
use super::policy::*;
use super::scrub_timeline::with_scrub_ring;
use horizon_client::{fast_hash::FxHashMap, particles::Particle};
use horizon_core::geometry::Vec3;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};

use super::scrub_continuity::*;

fn find_hand_frame(frames: &VecDeque<ClientContinuityTick>, tick: i64) -> Option<ClientContinuityTick> {
    frames
        .binary_search_by_key(&tick, |f| f.game_time)
        .ok()
        .map(|i| frames[i].clone())
}

fn find_mob_frame(
    frames: &VecDeque<MobContinuityTick>,
    tick: i64,
    dim: Dim,
) -> Option<MobContinuityTick> {
    frames
        .binary_search_by_key(&tick, |f| f.game_time)
        .ok()
        .and_then(|i| (frames[i].dim == dim).then(|| frames[i].clone()))
}

fn find_particle_frame(
    frames: &VecDeque<ParticleContinuityTick>,
    tick: i64,
    dim: Dim,
) -> Option<Arc<Vec<Particle>>> {
    frames
        .binary_search_by_key(&tick, |f| f.game_time)
        .ok()
        .and_then(|i| (frames[i].dim == dim).then(|| Arc::clone(&frames[i].particles)))
}

fn interpolate_swing_animation(
    left: &horizon_client::first_person::SwingState,
    right: &horizon_client::first_person::SwingState,
    alpha: f32,
) -> f32 {
    match (left.current, right.current) {
        (Some(_), Some(_)) => {
            if right.animation >= left.animation {
                left.animation + (right.animation - left.animation) * alpha
            } else {
                let wrapped = left.animation + ((right.animation + 1.0) - left.animation) * alpha;
                if wrapped >= 1.0 {
                    wrapped - 1.0
                } else {
                    wrapped
                }
            }
        }
        (Some(_), None) => left.animation + (1.0 - left.animation) * alpha,
        (None, Some(_)) => right.animation * alpha,
        (None, None) => 0.0,
    }
}

/// Applies captured hand, sway, equip height, and avatar bob continuity to scrub preview.
pub fn apply_hand_continuity_to_preview(
    game: &mut Game<'_>,
    left_tick: i64,
    right_tick: i64,
    alpha: f32,
    restore_inventory: bool,
    restore_motion: bool,
) -> bool {
    let (mut left_opt, mut right_opt) = with_continuity_cell(|cell| {
        let ring = cell.borrow();
        (
            find_hand_frame(&ring.hand_frames, left_tick),
            find_hand_frame(&ring.hand_frames, right_tick),
        )
    });
    if left_opt.is_none() {
        left_opt = with_scrub_ring(|sr| sr.lookup_disk_continuity(left_tick));
    }
    if right_opt.is_none() && right_tick != left_tick {
        right_opt = with_scrub_ring(|sr| sr.lookup_disk_continuity(right_tick));
    }
    let Some(left) = left_opt else {
        return false;
    };
    let right = right_opt.as_ref().unwrap_or(&left);
    let chosen = if alpha > 0.5 { right } else { &left };
    let sub_tick = left_tick != right_tick && alpha > 1e-4 && alpha < 1.0 - 1e-4;
    if restore_inventory {
        let prev_avatar = game.avatar;
        game.rreturn_restore_hand_continuity(&chosen.hand, false);
        // Align old == current in preview so engine camera_fraction() never replays sub-tick jumps.
        let (swing_anim, main_h, off_h, x_bob, y_bob, walk_dist, bob, cloak) = if sub_tick {
            (
                interpolate_swing_animation(&left.hand.swing, &right.hand.swing, alpha),
                left.hand.heights.main + (right.hand.heights.main - left.hand.heights.main) * alpha,
                left.hand.heights.off + (right.hand.heights.off - left.hand.heights.off) * alpha,
                left.hand.sway.x_bob + (right.hand.sway.x_bob - left.hand.sway.x_bob) * alpha,
                left.hand.sway.y_bob + (right.hand.sway.y_bob - left.hand.sway.y_bob) * alpha,
                left.hand.avatar.walk_dist
                    + (right.hand.avatar.walk_dist - left.hand.avatar.walk_dist) * alpha,
                left.hand.avatar.bob + (right.hand.avatar.bob - left.hand.avatar.bob) * alpha,
                [
                    left.hand.avatar.cloak[0]
                        + (right.hand.avatar.cloak[0] - left.hand.avatar.cloak[0])
                            * f64::from(alpha),
                    left.hand.avatar.cloak[1]
                        + (right.hand.avatar.cloak[1] - left.hand.avatar.cloak[1])
                            * f64::from(alpha),
                    left.hand.avatar.cloak[2]
                        + (right.hand.avatar.cloak[2] - left.hand.avatar.cloak[2])
                            * f64::from(alpha),
                ],
            )
        } else {
            (
                chosen.hand.swing.animation,
                chosen.hand.heights.main,
                chosen.hand.heights.off,
                chosen.hand.sway.x_bob,
                chosen.hand.sway.y_bob,
                chosen.hand.avatar.walk_dist,
                chosen.hand.avatar.bob,
                chosen.hand.avatar.cloak,
            )
        };
        game.swing.old_animation = swing_anim;
        game.swing.animation = swing_anim;
        game.heights.old_main = main_h;
        game.heights.main = main_h;
        game.heights.old_off = off_h;
        game.heights.off = off_h;
        game.sway.x_bob_o = x_bob;
        game.sway.x_bob = x_bob;
        game.sway.y_bob_o = y_bob;
        game.sway.y_bob = y_bob;
        if restore_motion {
            game.avatar.walk_dist_o = walk_dist;
            game.avatar.walk_dist = walk_dist;
            game.avatar.bob_o = bob;
            game.avatar.bob = bob;
            game.avatar.cloak_o = cloak;
            game.avatar.cloak = cloak;
        } else {
            game.avatar = prev_avatar;
        }
    }
    true
}

fn bracket_mob_keyframes(
    kfs: &VecDeque<MobContinuityTick>,
    target_time: f64,
    dim: Dim,
) -> (Option<MobContinuityTick>, Option<MobContinuityTick>, f32) {
    if kfs.is_empty() {
        return (None, None, 0.0);
    }
    let idx = kfs.partition_point(|f| (f.game_time as f64) <= target_time);
    let left = idx
        .checked_sub(1)
        .and_then(|i| kfs.get(i))
        .filter(|f| f.dim == dim)
        .cloned();
    let right = kfs.get(idx).filter(|f| f.dim == dim).cloned();
    let alpha = match (&left, &right) {
        (Some(l), Some(r)) if r.game_time > l.game_time => {
            ((target_time - l.game_time as f64) / (r.game_time - l.game_time) as f64)
                .clamp(0.0, 1.0) as f32
        }
        (None, Some(_)) => 1.0,
        _ => 0.0,
    };
    (left, right, alpha)
}

/// Applies full client mob animation clocks (`AnimState`, `ai.swing*`, `age`, `velocity`) to `game.mobs`.
pub fn apply_mob_visuals_from_continuity(
    game: &mut Game<'_>,
    left_tick: i64,
    right_tick: i64,
    alpha: f32,
    target_dim: Dim,
    align_prev: bool,
) {
    let target_time = left_tick as f64 + (right_tick - left_tick) as f64 * f64::from(alpha);
    let (left_frame, right_frame, eff_alpha, span_ticks) = with_continuity_cell(|cell| {
        let ring = cell.borrow();
        let l = find_mob_frame(&ring.mob_frames, left_tick, target_dim);
        let r = find_mob_frame(&ring.mob_frames, right_tick, target_dim);
        if l.is_some() || r.is_some() {
            (l, r, alpha, (right_tick - left_tick).abs())
        } else {
            let (kl, kr, ka) = bracket_mob_keyframes(&ring.mob_keyframes, target_time, target_dim);
            let span = match (&kl, &kr) {
                (Some(a), Some(b)) => (b.game_time - a.game_time).abs(),
                _ => 0,
            };
            (kl, kr, ka, span)
        }
    });
    if left_frame.is_none() && right_frame.is_none() {
        if align_prev {
            for mob in game.mobs.iter_mut() {
                align_mob_prev_fields(mob);
            }
        }
        return;
    }

    let mut left_map: HashMap<u32, MobContinuitySample> = HashMap::new();
    if let Some(lf) = &left_frame {
        for s in &lf.entries {
            left_map.insert(s.entry.id, s.clone());
        }
    }
    let mut right_map: HashMap<u32, MobContinuitySample> = HashMap::new();
    if let Some(rf) = &right_frame {
        for s in &rf.entries {
            right_map.insert(s.entry.id, s.clone());
        }
    }

    for mob in game.mobs.iter_mut() {
        let l = left_map.get(&mob.id);
        let r = right_map.get(&mob.id);
        match (l, r) {
            (Some(ls), Some(rs))
                if (Arc::ptr_eq(&ls.entry.kind, &mob.kind) || ls.entry.kind.id == mob.kind.id)
                    && (Arc::ptr_eq(&rs.entry.kind, &mob.kind)
                        || rs.entry.kind.id == mob.kind.id) =>
            {
                let chosen = if eff_alpha > 0.5 { rs } else { ls };
                let ce = &chosen.entry;
                if align_prev {
                    mob.yaw = ce.yaw;
                    mob.body_yaw = ce.body_yaw;
                    mob.head_yaw = ce.head_yaw;
                    mob.head_pitch = ce.head_pitch;
                    mob.limb_position = ce.limb_pos;
                    mob.limb_speed = ce.limb_speed;
                    mob.hurt_time = ce.hurt_time;
                    mob.death_time = ce.death_time;
                    mob.swell = ce.swell;
                }
                apply_mob_entry_common(mob, chosen);
                mob.velocity = lerp_vec3(ls.entry.vel, rs.entry.vel, eff_alpha);
                mob.anim = ce.anim.clone();
                let sub_tick = span_ticks > 0 && eff_alpha > 1e-4 && eff_alpha < 1.0 - 1e-4;
                if !align_prev && sub_tick {
                    let le = &ls.entry;
                    let re = &rs.entry;
                    mob.anim.attack_anim =
                        le.anim.attack_anim + (re.anim.attack_anim - le.anim.attack_anim) * eff_alpha;
                    mob.anim.flap = le.anim.flap + (re.anim.flap - le.anim.flap) * eff_alpha;
                    mob.anim.flap_speed =
                        le.anim.flap_speed + (re.anim.flap_speed - le.anim.flap_speed) * eff_alpha;
                    for (dst, (l, r)) in mob
                        .anim
                        .v
                        .iter_mut()
                        .zip(le.anim.v.iter().zip(re.anim.v.iter()))
                    {
                        *dst = *l + (*r - *l) * eff_alpha;
                    }
                }
                if align_prev {
                    align_mob_prev_fields(mob);
                } else {
                    align_mob_anim_prev(mob);
                }
            }
            (Some(only), None) | (None, Some(only))
                if Arc::ptr_eq(&only.entry.kind, &mob.kind) || only.entry.kind.id == mob.kind.id =>
            {
                let oe = &only.entry;
                if align_prev {
                    mob.yaw = oe.yaw;
                    mob.body_yaw = oe.body_yaw;
                    mob.head_yaw = oe.head_yaw;
                    mob.head_pitch = oe.head_pitch;
                    mob.limb_position = oe.limb_pos;
                    mob.limb_speed = oe.limb_speed;
                    mob.hurt_time = oe.hurt_time;
                    mob.death_time = oe.death_time;
                    mob.swell = oe.swell;
                }
                apply_mob_entry_common(mob, only);
                mob.velocity = oe.vel;
                mob.anim = oe.anim.clone();
                if align_prev {
                    align_mob_prev_fields(mob);
                } else {
                    align_mob_anim_prev(mob);
                }
            }
            _ => {
                if align_prev {
                    align_mob_prev_fields(mob);
                }
            }
        }
    }
}

fn push_particles_with_empty_drain(game: &mut Game<'_>, particles: Vec<Particle>) {
    game.particles.clear();
    if particles.is_empty() {
        return;
    }
    for p in particles {
        game.particles.push(p);
    }
    let level = horizon_client::particles::ParticleLevel {
        world: &game.world,
        facts: game.res.facts(),
        collision: game.res.collision(),
        player: game
            .player
            .as_ref()
            .map(|p| ([p.position.x, p.position.y, p.position.z], p.velocity.y)),
        cached_chunk: std::cell::Cell::new(None),
    };
    game.particles.tick(&level);
    game.particles.sounds.clear();
}

fn build_subtick_exact_particles(left: &[Particle], right: &[Particle], alpha: f32) -> Vec<Particle> {
    if left.is_empty() && right.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(left.len().max(right.len()));
    let mut matched_left = vec![false; left.len()];

    // O(N) spatial-age bucket index with flat linked-list chains (zero inner Vec allocations).
    let mut head: FxHashMap<(horizon_client::particles::ParticleType, i32, [u64; 3]), usize> =
        FxHashMap::default();
    head.reserve(left.len());
    let mut next_in_bucket = vec![usize::MAX; left.len()];
    for (idx, l) in left.iter().enumerate() {
        let key = (
            l.ty,
            l.age,
            [
                l.position[0].to_bits(),
                l.position[1].to_bits(),
                l.position[2].to_bits(),
            ],
        );
        if let Some(prev_head) = head.insert(key, idx) {
            next_in_bucket[idx] = prev_head;
        }
    }

    for r in right {
        let lookup = (
            r.ty,
            r.age.saturating_sub(1),
            [
                r.previous[0].to_bits(),
                r.previous[1].to_bits(),
                r.previous[2].to_bits(),
            ],
        );
        let mut matched_idx = None;
        if let Some(&first_idx) = head.get(&lookup) {
            let mut cur = first_idx;
            while cur != usize::MAX {
                if !matched_left[cur] {
                    matched_idx = Some(cur);
                    break;
                }
                cur = next_in_bucket[cur];
            }
        }
        if let Some(li) = matched_idx {
            matched_left[li] = true;
            let l = &left[li];
            let mut p = r.clone();
            p.previous = l.position;
            p.position = r.position;
            p.velocity = [
                l.velocity[0] + (r.velocity[0] - l.velocity[0]) * f64::from(alpha),
                l.velocity[1] + (r.velocity[1] - l.velocity[1]) * f64::from(alpha),
                l.velocity[2] + (r.velocity[2] - l.velocity[2]) * f64::from(alpha),
            ];
            out.push(p);
        } else if alpha > 0.5 {
            let mut p = r.clone();
            p.previous = p.position;
            out.push(p);
        }
    }

    if alpha <= 0.5 {
        for (idx, l) in left.iter().enumerate() {
            if !matched_left[idx] {
                let mut p = l.clone();
                p.previous = p.position;
                out.push(p);
            }
        }
    }
    out
}

#[inline]
pub fn preview_particle_phase(left_tick: i64, right_tick: i64, alpha: f32) -> u8 {
    let sub_tick = left_tick != right_tick && alpha > 1e-4 && alpha < 1.0 - 1e-4;
    if !sub_tick {
        if alpha > 0.5 { 3 } else { 0 }
    } else if alpha > 0.5 {
        2
    } else {
        1
    }
}

pub fn has_particle_continuity_for(
    left_tick: i64,
    right_tick: i64,
    alpha: f32,
    target_dim: Dim,
) -> bool {
    with_continuity_cell(|cell| {
        let ring = cell.borrow();
        let l = find_particle_frame(&ring.particle_frames, left_tick, target_dim).is_some();
        let r = find_particle_frame(&ring.particle_frames, right_tick, target_dim).is_some();
        (l && r) || (l && alpha <= 0.5) || (r && alpha > 0.5)
    })
}

/// Restores or interpolates exact `Particle` instances. Returns `true` if handled from exact snapshots.
pub fn apply_particle_continuity_to_game(
    game: &mut Game<'_>,
    left_tick: i64,
    right_tick: i64,
    alpha: f32,
    target_dim: Dim,
    _target_time_bits: u64,
    is_commit: bool,
) -> bool {
    let phase = preview_particle_phase(left_tick, right_tick, alpha);
    let cache_key = (target_dim, left_tick, right_tick, phase);
    if !is_commit {
        let same_frame = with_continuity_cell(|cell| {
            let ring = cell.borrow();
            ring.last_preview_particle_key == Some(cache_key)
        });
        if same_frame {
            return true;
        }
    }

    let (left_opt, right_opt, keyframe_opt) = with_continuity_cell(|cell| {
        let ring = cell.borrow();
        let l = find_particle_frame(&ring.particle_frames, left_tick, target_dim);
        let r = find_particle_frame(&ring.particle_frames, right_tick, target_dim);
        let kf = if is_commit && l.is_none() && r.is_none() {
            let target_t = if alpha > 0.5 { right_tick } else { left_tick };
            ring.particle_keyframes
                .iter()
                .rev()
                .find(|k| {
                    k.dim == target_dim
                        && k.game_time <= target_t
                        && target_t - k.game_time <= PARTICLE_KEYFRAME_STRIDE * 2
                })
                .map(|k| (k.game_time, Arc::clone(&k.particles)))
        } else {
            None
        };
        (l, r, kf)
    });

    if is_commit {
        let target_arc = if alpha > 0.5 {
            right_opt.or(left_opt)
        } else {
            left_opt.or(right_opt)
        };
        if let Some(exact) = target_arc {
            let mut out: Vec<Particle> = (*exact).clone();
            for p in &mut out {
                p.previous = p.position;
            }
            push_particles_with_empty_drain(game, out);
            with_continuity_cell(|cell| {
                cell.borrow_mut().last_preview_particle_key = None;
            });
            return true;
        }
        if let Some((kf_tick, kf_particles)) = keyframe_opt {
            let target_t = if alpha > 0.5 { right_tick } else { left_tick };
            push_particles_with_empty_drain(game, (*kf_particles).clone());
            let level = horizon_client::particles::ParticleLevel {
                world: &game.world,
                facts: game.res.facts(),
                collision: game.res.collision(),
                player: game
                    .player
                    .as_ref()
                    .map(|p| ([p.position.x, p.position.y, p.position.z], p.velocity.y)),
                cached_chunk: std::cell::Cell::new(None),
            };
            for _ in 0..(target_t - kf_tick).max(0) {
                game.particles.tick(&level);
            }
            game.particles.sounds.clear();
            with_continuity_cell(|cell| {
                cell.borrow_mut().last_preview_particle_key = None;
            });
            return true;
        }
        return false;
    }

    let sub_tick = left_tick != right_tick && alpha > 1e-4 && alpha < 1.0 - 1e-4;
    let handled = match (left_opt, right_opt) {
        (Some(l), Some(r)) => {
            let out = if !sub_tick {
                let src = if alpha > 0.5 { r } else { l };
                let mut exact = (*src).clone();
                for p in &mut exact {
                    p.previous = p.position;
                }
                exact
            } else {
                build_subtick_exact_particles(&l, &r, alpha)
            };
            push_particles_with_empty_drain(game, out);
            true
        }
        (Some(only), None) if alpha <= 0.5 => {
            let mut out = (*only).clone();
            for p in &mut out {
                p.previous = p.position;
            }
            push_particles_with_empty_drain(game, out);
            true
        }
        (None, Some(only)) if alpha > 0.5 => {
            let mut out = (*only).clone();
            for p in &mut out {
                p.previous = p.position;
            }
            push_particles_with_empty_drain(game, out);
            true
        }
        _ => false,
    };

    if handled {
        with_continuity_cell(|cell| {
            cell.borrow_mut().last_preview_particle_key = Some(cache_key);
        });
    }
    handled
}

/// Restores exact client hand, mining, mob animation, and particle continuity at scrub commit.
pub fn apply_scrub_commit_continuity(
    game: &mut Game<'_>,
    final_tick: i64,
    final_time: f64,
    policy: &RollbackPolicy,
    target_dim: Dim,
) -> bool {
    let hand_entry = with_continuity_cell(|cell| {
            let ring = cell.borrow();
            find_hand_frame(&ring.hand_frames, final_tick)
        })
        .or_else(|| with_scrub_ring(|sr| sr.lookup_disk_continuity(final_tick)));

    let had_hand = if let Some(entry) = hand_entry {
        if policy.player_inventory {
            let prev_avatar = game.avatar;
            let prev_ground_vel = game.player.as_ref().map(|p| (p.ground, p.velocity));
            game.rreturn_restore_hand_continuity(&entry.hand, true);
            if !policy.player_motion {
                game.avatar = prev_avatar;
                if let (Some(p), Some((g, v))) = (game.player.as_mut(), prev_ground_vel) {
                    p.ground = g;
                    p.velocity = v;
                }
            } else if !policy.player_position {
                if let (Some(p), Some((g, _))) = (game.player.as_mut(), prev_ground_vel) {
                    p.ground = g;
                }
            }
            game.rreturn_restore_remote_mining(entry.remote_mining.as_ref());
        } else {
            game.rreturn_restore_remote_mining(None);
        }
        true
    } else {
        game.rreturn_restore_remote_mining(None);
        false
    };

    game.rreturn_sync_held_attack_use();

    if policy.entities_presence {
        apply_mob_visuals_from_continuity(game, final_tick, final_tick, 0.0, target_dim, true);
        arm_post_commit_mob_continuity(game, final_tick, target_dim);
    }

    let _ = apply_particle_continuity_to_game(
        game,
        final_tick,
        final_tick,
        0.0,
        target_dim,
        final_time.to_bits(),
        true,
    );
    had_hand
}

/// Arms short-lived post-commit mob visual state so resurrected `AddEntity` mobs keep animations.
pub fn arm_post_commit_mob_continuity(game: &Game<'_>, target_tick: i64, target_dim: Dim) {
    with_continuity_cell(|cell| {
        let mut ring = cell.borrow_mut();
        let frame_entries = find_mob_frame(&ring.mob_frames, target_tick, target_dim);
        ring.post_commit_mobs.clear();
        if let Some(mf) = frame_entries {
            for s in mf.entries {
                ring.post_commit_mobs.insert(
                    s.entry.id,
                    PostCommitMobState {
                        sample: s,
                        ttl_ticks: POST_COMMIT_MOB_TTL_TICKS,
                    },
                );
            }
        }
        for m in game.mobs.iter() {
            ring.post_commit_mobs.insert(
                m.id,
                PostCommitMobState {
                    sample: MobContinuitySample {
                        entry: Arc::new(mob_visual_entry_from_live(m)),
                        age: m.age,
                        anim_ticks: m.extra.anim_ticks,
                    },
                    ttl_ticks: POST_COMMIT_MOB_TTL_TICKS,
                },
            );
        }
    });
}

/// Advances and expires post-commit mob continuity state once per client tick after commit.
pub fn tick_post_commit_mob_continuity() {
    with_continuity_cell(|cell| {
        let mut ring = cell.borrow_mut();
        if ring.post_commit_mobs.is_empty() {
            return;
        }
        ring.post_commit_mobs.retain(|_, st| {
            st.ttl_ticks = st.ttl_ticks.saturating_sub(1);
            st.ttl_ticks > 0
        });
    });
}

/// Mixin callback on `Game::spawn_entity` (`RETURN`) to preserve animations across server respawn.
pub fn on_remote_spawn_entity_post(game: &mut Game<'_>, id: i32) {
    let saved = with_continuity_cell(|cell| {
        let mut ring = cell.borrow_mut();
        ring.post_commit_mobs.remove(&(id as u32))
    });
    let Some(state) = saved else {
        return;
    };
    let s = &state.sample;
    let e = &s.entry;
    if let Some(mob) = game.mobs.iter_mut().find(|m| m.id == e.id)
        && (Arc::ptr_eq(&mob.kind, &e.kind) || mob.kind.id == e.kind.id)
    {
        mob.velocity = e.vel;
        mob.yaw = e.yaw;
        mob.body_yaw = e.body_yaw;
        mob.head_yaw = e.head_yaw;
        mob.head_pitch = e.head_pitch;
        mob.limb_position = e.limb_pos;
        mob.limb_speed = e.limb_speed;
        mob.hurt_time = e.hurt_time;
        mob.death_time = e.death_time;
        mob.swell = e.swell;
        apply_mob_entry_common(mob, s);
        mob.anim = e.anim.clone();
        align_mob_prev_fields(mob);
    }
}
