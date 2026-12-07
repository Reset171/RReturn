use super::super::{Dim, Game, Mob};
use super::policy::*;
use super::scrub_timeline::with_scrub_ring;
use horizon_client::{fast_hash::FxHashMap, particles::Particle};
use horizon_core::geometry::Vec3;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};

const MAX_HAND_CONTINUITY_TICKS: usize = 24_000;
const MOB_CONTINUITY_BUDGET_BYTES: usize = 24 * 1024 * 1024;
const MOB_KEYFRAME_BUDGET_BYTES: usize = 8 * 1024 * 1024;
const MOB_KEYFRAME_STRIDE: i64 = 8;
const PARTICLE_CONTINUITY_BUDGET_BYTES: usize = 24 * 1024 * 1024;
const PARTICLE_KEYFRAME_BUDGET_BYTES: usize = 8 * 1024 * 1024;
const PARTICLE_KEYFRAME_STRIDE: i64 = 16;
const POST_COMMIT_MOB_TTL_TICKS: u8 = 4;

fn empty_particles_arc() -> &'static Arc<Vec<Particle>> {
    static EMPTY: OnceLock<Arc<Vec<Particle>>> = OnceLock::new();
    EMPTY.get_or_init(|| Arc::new(Vec::new()))
}

#[derive(Clone)]
pub struct ClientContinuityTick {
    pub game_time: i64,
    pub dim: Dim,
    pub hand: Arc<ClientHandContinuitySnapshot>,
    pub remote_mining: Option<RemoteMiningSnapshot>,
}

#[derive(Clone)]
pub struct MobVisualEntry {
    pub id: u32,
    pub kind_id: String,
    pub pos: [f64; 3],
    pub vel: Vec3,
    pub prev_vel: Vec3,
    pub yaw: f32,
    pub body_yaw: f32,
    pub head_yaw: f32,
    pub head_pitch: f32,
    pub limb_pos: f32,
    pub limb_speed: f32,
    pub hurt_time: i32,
    pub death_time: i32,
    pub swell: i32,
    pub age: u32,
    pub on_ground: bool,
    pub ai_swinging: bool,
    pub ai_swing_time: i32,
    pub ai_swing_duration: i32,
    pub ai_body: horizon_client::mobs::control::BodyRotation,
    pub anim: horizon_client::mobs::anim::AnimState,
    pub anim_ticks: i32,
    pub swing_right_arm: Option<bool>,
    pub swing_stab: bool,
    pub flag: bool,
    pub flag2: bool,
    pub using_item: i32,
    pub using_off_hand: bool,
    pub avatar_pose: horizon_client::pose::Pose,
    pub pose: u8,
    pub synced_pose: u8,
    pub crouching: bool,
    pub sprinting: bool,
}

#[derive(Clone)]
struct MobContinuityTick {
    game_time: i64,
    dim: Dim,
    entries: Vec<Arc<MobVisualEntry>>,
    approx_bytes: usize,
}

#[derive(Clone)]
struct ParticleContinuityTick {
    game_time: i64,
    dim: Dim,
    particles: Arc<Vec<Particle>>,
    approx_bytes: usize,
}

#[derive(Clone)]
struct PostCommitMobState {
    entry: Arc<MobVisualEntry>,
    ttl_ticks: u8,
}

#[derive(Default)]
struct ClientContinuityRing {
    hand_frames: VecDeque<ClientContinuityTick>,
    mob_frames: VecDeque<MobContinuityTick>,
    mob_bytes: usize,
    mob_keyframes: VecDeque<MobContinuityTick>,
    mob_kf_bytes: usize,
    last_mobs_by_id: HashMap<u32, Arc<MobVisualEntry>>,
    particle_frames: VecDeque<ParticleContinuityTick>,
    particle_bytes: usize,
    particle_keyframes: VecDeque<ParticleContinuityTick>,
    particle_kf_bytes: usize,
    last_preview_particle_key: Option<(Dim, u64)>,
    post_commit_mobs: HashMap<u32, PostCommitMobState>,
}

thread_local! {
    static CLIENT_CONTINUITY: RefCell<ClientContinuityRing> =
        RefCell::new(ClientContinuityRing::default());
}

fn hand_continuity_eq(a: &ClientHandContinuitySnapshot, b: &ClientHandContinuitySnapshot) -> bool {
    a.swing == b.swing
        && a.swings_started == b.swings_started
        && a.heights == b.heights
        && a.sway == b.sway
        && a.hand_strength == b.hand_strength
        && a.visible_hands == b.visible_hands
        && a.hands_replaced == b.hands_replaced
        && a.clicks == b.clicks
        && a.attack_ticks == b.attack_ticks
        && a.attack_item == b.attack_item
        && a.hotbar_pop == b.hotbar_pop
        && a.mining.map(|m| (m.0, m.1.to_bits(), m.2.to_bits(), m.3))
            == b.mining.map(|m| (m.0, m.1.to_bits(), m.2.to_bits(), m.3))
        && a.destroy_delay == b.destroy_delay
        && a.destroying == b.destroying
        && a.using == b.using
        && a.use_duration == b.use_duration
        && a.use_delay == b.use_delay
        && a.use_start_ticks_set == b.use_start_ticks_set
        && a.use_start_item == b.use_start_item
        && a.avatar == b.avatar
        && a.player_ground == b.player_ground
        && a.player_velocity == b.player_velocity
}

fn anim_state_eq(
    a: &horizon_client::mobs::anim::AnimState,
    b: &horizon_client::mobs::anim::AnimState,
) -> bool {
    a.attack_anim.to_bits() == b.attack_anim.to_bits()
        && a.flap.to_bits() == b.flap.to_bits()
        && a.flap_speed.to_bits() == b.flap_speed.to_bits()
        && a.flapping.to_bits() == b.flapping.to_bits()
        && a.v.iter().map(|x| x.to_bits()).eq(b.v.iter().map(|x| x.to_bits()))
        && a.states
            .iter()
            .map(|s| s.started.map(f32::to_bits))
            .eq(b.states.iter().map(|s| s.started.map(f32::to_bits)))
}

fn mob_visual_entry_from_live(m: &Mob) -> MobVisualEntry {
    MobVisualEntry {
        id: m.id,
        kind_id: m.kind.id.clone(),
        pos: [m.position.x, m.position.y, m.position.z],
        vel: m.velocity,
        prev_vel: m.extra.previous_velocity,
        yaw: m.yaw,
        body_yaw: m.body_yaw,
        head_yaw: m.head_yaw,
        head_pitch: m.head_pitch,
        limb_pos: m.limb_position,
        limb_speed: m.limb_speed,
        hurt_time: m.hurt_time,
        death_time: m.death_time,
        swell: m.swell,
        age: m.age,
        on_ground: m.on_ground,
        ai_swinging: m.ai.swinging,
        ai_swing_time: m.ai.swing_time,
        ai_swing_duration: m.ai.swing_duration,
        ai_body: m.ai.body.clone(),
        anim: m.anim.clone(),
        anim_ticks: m.extra.anim_ticks,
        swing_right_arm: m.extra.swing_right_arm,
        swing_stab: m.extra.swing_stab,
        flag: m.extra.flag,
        flag2: m.extra.flag2,
        using_item: m.extra.using_item,
        using_off_hand: m.extra.using_off_hand,
        avatar_pose: m.extra.avatar_pose,
        pose: m.extra.pose,
        synced_pose: m.extra.synced_pose,
        crouching: m.extra.crouching,
        sprinting: m.extra.sprinting,
    }
}

fn mob_visual_entry_eq(a: &MobVisualEntry, b: &MobVisualEntry) -> bool {
    a.id == b.id
        && a.age == b.age
        && a.on_ground == b.on_ground
        && a.pos == b.pos
        && a.vel == b.vel
        && a.prev_vel == b.prev_vel
        && a.yaw.to_bits() == b.yaw.to_bits()
        && a.body_yaw.to_bits() == b.body_yaw.to_bits()
        && a.head_yaw.to_bits() == b.head_yaw.to_bits()
        && a.head_pitch.to_bits() == b.head_pitch.to_bits()
        && a.limb_pos.to_bits() == b.limb_pos.to_bits()
        && a.limb_speed.to_bits() == b.limb_speed.to_bits()
        && a.hurt_time == b.hurt_time
        && a.death_time == b.death_time
        && a.swell == b.swell
        && a.ai_swinging == b.ai_swinging
        && a.ai_swing_time == b.ai_swing_time
        && a.ai_swing_duration == b.ai_swing_duration
        && a.anim_ticks == b.anim_ticks
        && a.swing_right_arm == b.swing_right_arm
        && a.swing_stab == b.swing_stab
        && a.flag == b.flag
        && a.flag2 == b.flag2
        && a.using_item == b.using_item
        && a.using_off_hand == b.using_off_hand
        && a.avatar_pose == b.avatar_pose
        && a.pose == b.pose
        && a.synced_pose == b.synced_pose
        && a.crouching == b.crouching
        && a.sprinting == b.sprinting
        && a.kind_id == b.kind_id
        && anim_state_eq(&a.anim, &b.anim)
}

fn lerp_vec3(a: Vec3, b: Vec3, alpha: f32) -> Vec3 {
    let t = f64::from(alpha);
    Vec3::new(
        a.x + (b.x - a.x) * t,
        a.y + (b.y - a.y) * t,
        a.z + (b.z - a.z) * t,
    )
}

fn apply_mob_entry_common(mob: &mut Mob, e: &MobVisualEntry) {
    mob.age = e.age;
    mob.on_ground = e.on_ground;
    mob.ai.swinging = e.ai_swinging;
    mob.ai.swing_time = e.ai_swing_time;
    mob.ai.swing_duration = e.ai_swing_duration;
    mob.ai.body = e.ai_body.clone();
    mob.extra.anim_ticks = e.anim_ticks;
    mob.extra.previous_velocity = e.prev_vel;
    mob.extra.swing_right_arm = e.swing_right_arm;
    mob.extra.swing_stab = e.swing_stab;
    mob.extra.flag = e.flag;
    mob.extra.flag2 = e.flag2;
    mob.extra.using_item = e.using_item;
    mob.extra.using_off_hand = e.using_off_hand;
    mob.extra.avatar_pose = e.avatar_pose;
    mob.extra.pose = e.pose;
    mob.extra.synced_pose = e.synced_pose;
    mob.extra.crouching = e.crouching;
    mob.extra.sprinting = e.sprinting;
}

fn align_mob_anim_prev(mob: &mut Mob) {
    mob.anim.attack_anim_o = mob.anim.attack_anim;
    mob.anim.flap_o = mob.anim.flap;
    mob.anim.flap_speed_o = mob.anim.flap_speed;
    mob.anim.vo = mob.anim.v;
}

fn align_mob_prev_fields(mob: &mut Mob) {
    mob.previous = mob.position;
    mob.previous_yaw = mob.yaw;
    mob.previous_body_yaw = mob.body_yaw;
    mob.previous_head_yaw = mob.head_yaw;
    mob.previous_head_pitch = mob.head_pitch;
    mob.previous_limb_speed = mob.limb_speed;
    mob.previous_swell = mob.swell;
    align_mob_anim_prev(mob);
}

/// Captures exact client hand, mob animation, and particle snapshots for `game_time`.
pub fn capture_client_continuity_tick(game: &Game<'_>, game_time: i64) {
    let hand_raw = game.rreturn_capture_hand_continuity();
    let remote_mining = game.rreturn_capture_remote_mining();
    let live_particles_vec: Vec<Particle> = game.particles.live().cloned().collect();

    CLIENT_CONTINUITY.with(|cell| {
        let mut ring = cell.borrow_mut();
        if let Some(back) = ring.hand_frames.back()
            && back.game_time == game_time
        {
            ring.hand_frames.pop_back();
        }
        let hand_arc = if let Some(prev) = ring.hand_frames.back()
            && hand_continuity_eq(&prev.hand, &hand_raw)
        {
            Arc::clone(&prev.hand)
        } else {
            Arc::new(hand_raw)
        };
        ring.hand_frames.push_back(ClientContinuityTick {
            game_time,
            dim: game.dim,
            hand: hand_arc,
            remote_mining,
        });
        while ring.hand_frames.len() > MAX_HAND_CONTINUITY_TICKS {
            ring.hand_frames.pop_front();
        }

        if let Some(back) = ring.mob_frames.back()
            && back.game_time == game_time
        {
            if let Some(old) = ring.mob_frames.pop_back() {
                ring.mob_bytes = ring.mob_bytes.saturating_sub(old.approx_bytes);
            }
        }
        let mut entries = Vec::with_capacity(game.mobs.len());
        let mut new_bytes = 0usize;
        let mut seen_ids = HashMap::with_capacity(game.mobs.len());
        for m in game.mobs.iter() {
            let candidate = mob_visual_entry_from_live(m);
            let arc = if let Some(prev) = ring.last_mobs_by_id.get(&m.id)
                && mob_visual_entry_eq(prev, &candidate)
            {
                Arc::clone(prev)
            } else {
                new_bytes += std::mem::size_of::<MobVisualEntry>();
                Arc::new(candidate)
            };
            seen_ids.insert(m.id, Arc::clone(&arc));
            entries.push(arc);
        }
        ring.last_mobs_by_id = seen_ids;
        let approx_mob_bytes = new_bytes + entries.len() * std::mem::size_of::<Arc<MobVisualEntry>>() + 64;
        ring.mob_bytes = ring.mob_bytes.saturating_add(approx_mob_bytes);
        let kf_entries = if game_time.rem_euclid(MOB_KEYFRAME_STRIDE) == 0 && !entries.is_empty() {
            Some(entries.clone())
        } else {
            None
        };
        ring.mob_frames.push_back(MobContinuityTick {
            game_time,
            dim: game.dim,
            entries,
            approx_bytes: approx_mob_bytes,
        });
        while ring.mob_bytes > MOB_CONTINUITY_BUDGET_BYTES && ring.mob_frames.len() > 2 {
            if let Some(old) = ring.mob_frames.pop_front() {
                ring.mob_bytes = ring.mob_bytes.saturating_sub(old.approx_bytes);
            }
        }
        if let Some(kf_vec) = kf_entries {
            if let Some(back) = ring.mob_keyframes.back()
                && back.game_time == game_time
            {
                if let Some(old) = ring.mob_keyframes.pop_back() {
                    ring.mob_kf_bytes = ring.mob_kf_bytes.saturating_sub(old.approx_bytes);
                }
            }
            let kf_bytes = kf_vec.len() * std::mem::size_of::<MobVisualEntry>() + 64;
            ring.mob_kf_bytes = ring.mob_kf_bytes.saturating_add(kf_bytes);
            ring.mob_keyframes.push_back(MobContinuityTick {
                game_time,
                dim: game.dim,
                entries: kf_vec,
                approx_bytes: kf_bytes,
            });
            while ring.mob_kf_bytes > MOB_KEYFRAME_BUDGET_BYTES && ring.mob_keyframes.len() > 2 {
                if let Some(old) = ring.mob_keyframes.pop_front() {
                    ring.mob_kf_bytes = ring.mob_kf_bytes.saturating_sub(old.approx_bytes);
                }
            }
        }

        if let Some(back) = ring.particle_frames.back()
            && back.game_time == game_time
        {
            if let Some(old) = ring.particle_frames.pop_back() {
                ring.particle_bytes = ring.particle_bytes.saturating_sub(old.approx_bytes);
            }
        }
        let (p_arc, p_bytes) = if live_particles_vec.is_empty() {
            (Arc::clone(empty_particles_arc()), 32usize)
        } else {
            let b = live_particles_vec.len() * std::mem::size_of::<Particle>() + 64;
            (Arc::new(live_particles_vec), b)
        };
        ring.particle_bytes = ring.particle_bytes.saturating_add(p_bytes);
        ring.particle_frames.push_back(ParticleContinuityTick {
            game_time,
            dim: game.dim,
            particles: Arc::clone(&p_arc),
            approx_bytes: p_bytes,
        });
        while ring.particle_bytes > PARTICLE_CONTINUITY_BUDGET_BYTES && ring.particle_frames.len() > 2 {
            if let Some(old) = ring.particle_frames.pop_front() {
                ring.particle_bytes = ring.particle_bytes.saturating_sub(old.approx_bytes);
            }
        }

        if game_time.rem_euclid(PARTICLE_KEYFRAME_STRIDE) == 0 && !p_arc.is_empty() {
            if let Some(back) = ring.particle_keyframes.back()
                && back.game_time == game_time
            {
                if let Some(old) = ring.particle_keyframes.pop_back() {
                    ring.particle_kf_bytes = ring.particle_kf_bytes.saturating_sub(old.approx_bytes);
                }
            }
            ring.particle_kf_bytes = ring.particle_kf_bytes.saturating_add(p_bytes);
            ring.particle_keyframes.push_back(ParticleContinuityTick {
                game_time,
                dim: game.dim,
                particles: p_arc,
                approx_bytes: p_bytes,
            });
            while ring.particle_kf_bytes > PARTICLE_KEYFRAME_BUDGET_BYTES
                && ring.particle_keyframes.len() > 1
            {
                if let Some(old) = ring.particle_keyframes.pop_front() {
                    ring.particle_kf_bytes = ring.particle_kf_bytes.saturating_sub(old.approx_bytes);
                }
            }
        }
    });
}

/// Drops continuity history strictly after `max_tick` when future ticks are overwritten.
pub fn truncate_client_continuity_after(max_tick: i64) {
    CLIENT_CONTINUITY.with(|cell| {
        let mut ring = cell.borrow_mut();
        while ring.hand_frames.back().is_some_and(|f| f.game_time > max_tick) {
            ring.hand_frames.pop_back();
        }
        while ring.mob_frames.back().is_some_and(|f| f.game_time > max_tick) {
            if let Some(old) = ring.mob_frames.pop_back() {
                ring.mob_bytes = ring.mob_bytes.saturating_sub(old.approx_bytes);
            }
        }
        while ring
            .mob_keyframes
            .back()
            .is_some_and(|f| f.game_time > max_tick)
        {
            if let Some(old) = ring.mob_keyframes.pop_back() {
                ring.mob_kf_bytes = ring.mob_kf_bytes.saturating_sub(old.approx_bytes);
            }
        }
        let refreshed = ring
            .mob_frames
            .back()
            .map(|last| {
                last.entries
                    .iter()
                    .map(|e| (e.id, Arc::clone(e)))
                    .collect()
            })
            .unwrap_or_default();
        ring.last_mobs_by_id = refreshed;
        while ring
            .particle_frames
            .back()
            .is_some_and(|f| f.game_time > max_tick)
        {
            if let Some(old) = ring.particle_frames.pop_back() {
                ring.particle_bytes = ring.particle_bytes.saturating_sub(old.approx_bytes);
            }
        }
        while ring
            .particle_keyframes
            .back()
            .is_some_and(|f| f.game_time > max_tick)
        {
            if let Some(old) = ring.particle_keyframes.pop_back() {
                ring.particle_kf_bytes = ring.particle_kf_bytes.saturating_sub(old.approx_bytes);
            }
        }
        ring.last_preview_particle_key = None;
    });
}

/// Trims oldest continuity history below `min_tick`.
pub fn trim_client_continuity_before(min_tick: i64) {
    CLIENT_CONTINUITY.with(|cell| {
        let mut ring = cell.borrow_mut();
        while ring.hand_frames.front().is_some_and(|f| f.game_time < min_tick) {
            ring.hand_frames.pop_front();
        }
        while ring.mob_frames.front().is_some_and(|f| f.game_time < min_tick) {
            if let Some(old) = ring.mob_frames.pop_front() {
                ring.mob_bytes = ring.mob_bytes.saturating_sub(old.approx_bytes);
            }
        }
        while ring
            .mob_keyframes
            .front()
            .is_some_and(|f| f.game_time < min_tick)
        {
            if let Some(old) = ring.mob_keyframes.pop_front() {
                ring.mob_kf_bytes = ring.mob_kf_bytes.saturating_sub(old.approx_bytes);
            }
        }
        while ring
            .particle_frames
            .front()
            .is_some_and(|f| f.game_time < min_tick)
        {
            if let Some(old) = ring.particle_frames.pop_front() {
                ring.particle_bytes = ring.particle_bytes.saturating_sub(old.approx_bytes);
            }
        }
        while ring
            .particle_keyframes
            .front()
            .is_some_and(|f| f.game_time < min_tick)
        {
            if let Some(old) = ring.particle_keyframes.pop_front() {
                ring.particle_kf_bytes = ring.particle_kf_bytes.saturating_sub(old.approx_bytes);
            }
        }
    });
}

/// Clears all stored continuity buffers (e.g. world unload or scrub ring clear).
pub fn clear_client_continuity() {
    CLIENT_CONTINUITY.with(|cell| {
        *cell.borrow_mut() = ClientContinuityRing::default();
    });
}

/// Clones captured hand/remote-mining continuity entries in `[min_tick..=max_tick]`.
pub fn snapshot_hand_continuity_range(min_tick: i64, max_tick: i64) -> Vec<ClientContinuityTick> {
    CLIENT_CONTINUITY.with(|cell| {
        let ring = cell.borrow();
        let start = ring
            .hand_frames
            .partition_point(|f| f.game_time < min_tick);
        let mut out = Vec::new();
        for f in ring.hand_frames.iter().skip(start) {
            if f.game_time > max_tick {
                break;
            }
            out.push(f.clone());
        }
        out
    })
}

/// Resets the paused-frame particle render cache so the next preview frame refreshes particles.
pub fn invalidate_preview_particle_cache() {
    CLIENT_CONTINUITY.with(|cell| {
        cell.borrow_mut().last_preview_particle_key = None;
    });
}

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
    let (mut left_opt, mut right_opt) = CLIENT_CONTINUITY.with(|cell| {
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
    let (left_frame, right_frame, eff_alpha, span_ticks) = CLIENT_CONTINUITY.with(|cell| {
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

    let mut left_map: HashMap<u32, Arc<MobVisualEntry>> = HashMap::new();
    if let Some(lf) = &left_frame {
        for e in &lf.entries {
            left_map.insert(e.id, Arc::clone(e));
        }
    }
    let mut right_map: HashMap<u32, Arc<MobVisualEntry>> = HashMap::new();
    if let Some(rf) = &right_frame {
        for e in &rf.entries {
            right_map.insert(e.id, Arc::clone(e));
        }
    }

    for mob in game.mobs.iter_mut() {
        let l = left_map.get(&mob.id);
        let r = right_map.get(&mob.id);
        match (l, r) {
            (Some(le), Some(re)) if le.kind_id == mob.kind.id && re.kind_id == mob.kind.id => {
                let chosen = if eff_alpha > 0.5 { re } else { le };
                if align_prev {
                    mob.yaw = chosen.yaw;
                    mob.body_yaw = chosen.body_yaw;
                    mob.head_yaw = chosen.head_yaw;
                    mob.head_pitch = chosen.head_pitch;
                    mob.limb_position = chosen.limb_pos;
                    mob.limb_speed = chosen.limb_speed;
                    mob.hurt_time = chosen.hurt_time;
                    mob.death_time = chosen.death_time;
                    mob.swell = chosen.swell;
                }
                apply_mob_entry_common(mob, chosen);
                mob.velocity = lerp_vec3(le.vel, re.vel, eff_alpha);
                mob.anim = chosen.anim.clone();
                let sub_tick = span_ticks > 0 && eff_alpha > 1e-4 && eff_alpha < 1.0 - 1e-4;
                if !align_prev && sub_tick {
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
            (Some(only), None) | (None, Some(only)) if only.kind_id == mob.kind.id => {
                if align_prev {
                    mob.yaw = only.yaw;
                    mob.body_yaw = only.body_yaw;
                    mob.head_yaw = only.head_yaw;
                    mob.head_pitch = only.head_pitch;
                    mob.limb_position = only.limb_pos;
                    mob.limb_speed = only.limb_speed;
                    mob.hurt_time = only.hurt_time;
                    mob.death_time = only.death_time;
                    mob.swell = only.swell;
                }
                apply_mob_entry_common(mob, only);
                mob.velocity = only.vel;
                mob.anim = only.anim.clone();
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

/// Restores or interpolates exact `Particle` instances. Returns `true` if handled from exact snapshots.
pub fn apply_particle_continuity_to_game(
    game: &mut Game<'_>,
    left_tick: i64,
    right_tick: i64,
    alpha: f32,
    target_dim: Dim,
    target_time_bits: u64,
    is_commit: bool,
) -> bool {
    if !is_commit {
        let same_frame = CLIENT_CONTINUITY.with(|cell| {
            let ring = cell.borrow();
            ring.last_preview_particle_key == Some((target_dim, target_time_bits))
        });
        if same_frame {
            return true;
        }
    }

    let (left_opt, right_opt, keyframe_opt) = CLIENT_CONTINUITY.with(|cell| {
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
            CLIENT_CONTINUITY.with(|cell| {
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
            CLIENT_CONTINUITY.with(|cell| {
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
        CLIENT_CONTINUITY.with(|cell| {
            cell.borrow_mut().last_preview_particle_key = Some((target_dim, target_time_bits));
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
    let hand_entry = CLIENT_CONTINUITY
        .with(|cell| {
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
    CLIENT_CONTINUITY.with(|cell| {
        let mut ring = cell.borrow_mut();
        let frame_entries = find_mob_frame(&ring.mob_frames, target_tick, target_dim);
        ring.post_commit_mobs.clear();
        if let Some(mf) = frame_entries {
            for e in mf.entries {
                ring.post_commit_mobs.insert(
                    e.id,
                    PostCommitMobState {
                        entry: e,
                        ttl_ticks: POST_COMMIT_MOB_TTL_TICKS,
                    },
                );
            }
        }
        for m in game.mobs.iter() {
            ring.post_commit_mobs.insert(
                m.id,
                PostCommitMobState {
                    entry: Arc::new(mob_visual_entry_from_live(m)),
                    ttl_ticks: POST_COMMIT_MOB_TTL_TICKS,
                },
            );
        }
    });
}

/// Advances and expires post-commit mob continuity state once per client tick after commit.
pub fn tick_post_commit_mob_continuity() {
    CLIENT_CONTINUITY.with(|cell| {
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
    let saved = CLIENT_CONTINUITY.with(|cell| {
        let mut ring = cell.borrow_mut();
        ring.post_commit_mobs.remove(&(id as u32))
    });
    let Some(state) = saved else {
        return;
    };
    let e = &state.entry;
    if let Some(mob) = game.mobs.iter_mut().find(|m| m.id == e.id)
        && mob.kind.id == e.kind_id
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
        apply_mob_entry_common(mob, e);
        mob.anim = e.anim.clone();
        align_mob_prev_fields(mob);
    }
}
