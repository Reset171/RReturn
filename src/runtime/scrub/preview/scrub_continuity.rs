use super::super::{Dim, Game, Mob};
use super::policy::*;
use super::scrub_timeline::with_scrub_ring;
use horizon_client::{fast_hash::FxHashMap, particles::Particle};
use horizon_core::geometry::Vec3;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};

const MAX_HAND_CONTINUITY_TICKS: usize = 24_000;
const MOB_CONTINUITY_BUDGET_BYTES: usize = 8 * 1024 * 1024;
const MOB_KEYFRAME_BUDGET_BYTES: usize = 2 * 1024 * 1024;
const MOB_KEYFRAME_STRIDE: i64 = 8;
pub const PARTICLE_CONTINUITY_BUDGET_BYTES: usize = 6 * 1024 * 1024;
const PARTICLE_KEYFRAME_BUDGET_BYTES: usize = 2 * 1024 * 1024;
const PARTICLE_KEYFRAME_STRIDE: i64 = 16;
const POST_COMMIT_MOB_TTL_TICKS: u8 = 4;

pub fn empty_particles_arc() -> &'static Arc<Vec<Particle>> {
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
    pub kind: Arc<horizon_client::mobs::MobType>,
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
    pub on_ground: bool,
    pub ai_swinging: bool,
    pub ai_swing_time: i32,
    pub ai_swing_duration: i32,
    pub ai_body: horizon_client::mobs::control::BodyRotation,
    pub anim: horizon_client::mobs::anim::AnimState,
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
pub struct MobContinuitySample {
    pub entry: Arc<MobVisualEntry>,
    pub age: u32,
    pub anim_ticks: i32,
}

#[derive(Clone)]
pub struct MobContinuityTick {
    pub game_time: i64,
    pub dim: Dim,
    pub entries: Vec<MobContinuitySample>,
    pub approx_bytes: usize,
}

#[derive(Clone)]
pub struct ParticleContinuityTick {
    pub game_time: i64,
    pub dim: Dim,
    pub particles: Arc<Vec<Particle>>,
    pub approx_bytes: usize,
}

#[derive(Clone)]
pub struct PostCommitMobState {
    pub sample: MobContinuitySample,
    pub ttl_ticks: u8,
}

#[derive(Default)]
pub struct ClientContinuityRing {
    pub hand_frames: VecDeque<ClientContinuityTick>,
    pub mob_frames: VecDeque<MobContinuityTick>,
    pub mob_bytes: usize,
    pub mob_keyframes: VecDeque<MobContinuityTick>,
    pub mob_kf_bytes: usize,
    pub last_mobs_by_id: HashMap<u32, Arc<MobVisualEntry>>,
    pub particle_frames: VecDeque<ParticleContinuityTick>,
    pub particle_bytes: usize,
    pub particle_keyframes: VecDeque<ParticleContinuityTick>,
    pub particle_kf_bytes: usize,
    pub last_preview_particle_key: Option<(Dim, i64, i64, u8)>,
    pub post_commit_mobs: HashMap<u32, PostCommitMobState>,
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

pub fn mob_visual_entry_from_live(m: &Mob) -> MobVisualEntry {
    MobVisualEntry {
        id: m.id,
        kind: Arc::clone(&m.kind),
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
        on_ground: m.on_ground,
        ai_swinging: m.ai.swinging,
        ai_swing_time: m.ai.swing_time,
        ai_swing_duration: m.ai.swing_duration,
        ai_body: m.ai.body.clone(),
        anim: m.anim.clone(),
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

pub fn mob_visual_entry_eq(a: &MobVisualEntry, b: &MobVisualEntry) -> bool {
    a.id == b.id
        && a.on_ground == b.on_ground
        && a.pos[0].to_bits() == b.pos[0].to_bits()
        && a.pos[1].to_bits() == b.pos[1].to_bits()
        && a.pos[2].to_bits() == b.pos[2].to_bits()
        && a.vel.x.to_bits() == b.vel.x.to_bits()
        && a.vel.y.to_bits() == b.vel.y.to_bits()
        && a.vel.z.to_bits() == b.vel.z.to_bits()
        && a.prev_vel.x.to_bits() == b.prev_vel.x.to_bits()
        && a.prev_vel.y.to_bits() == b.prev_vel.y.to_bits()
        && a.prev_vel.z.to_bits() == b.prev_vel.z.to_bits()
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
        && a.ai_body.mob_passenger == b.ai_body.mob_passenger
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
        && (Arc::ptr_eq(&a.kind, &b.kind) || a.kind.id == b.kind.id)
        && anim_state_eq(&a.anim, &b.anim)
}

pub fn lerp_vec3(a: Vec3, b: Vec3, alpha: f32) -> Vec3 {
    let t = f64::from(alpha);
    Vec3::new(
        a.x + (b.x - a.x) * t,
        a.y + (b.y - a.y) * t,
        a.z + (b.z - a.z) * t,
    )
}

pub fn apply_mob_entry_common(mob: &mut Mob, s: &MobContinuitySample) {
    let e = &s.entry;
    mob.age = s.age;
    mob.on_ground = e.on_ground;
    mob.ai.swinging = e.ai_swinging;
    mob.ai.swing_time = e.ai_swing_time;
    mob.ai.swing_duration = e.ai_swing_duration;
    mob.ai.body = e.ai_body.clone();
    mob.extra.anim_ticks = s.anim_ticks;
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

pub fn align_mob_anim_prev(mob: &mut Mob) {
    mob.anim.attack_anim_o = mob.anim.attack_anim;
    mob.anim.flap_o = mob.anim.flap;
    mob.anim.flap_speed_o = mob.anim.flap_speed;
    mob.anim.vo = mob.anim.v;
}

pub fn align_mob_prev_fields(mob: &mut Mob) {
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
            entries.push(MobContinuitySample {
                entry: arc,
                age: m.age,
                anim_ticks: m.extra.anim_ticks,
            });
        }
        ring.last_mobs_by_id = seen_ids;
        let approx_mob_bytes =
            new_bytes + entries.len() * std::mem::size_of::<MobContinuitySample>() + 64;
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
            let kf_bytes = new_bytes
                + kf_vec.len() * (std::mem::size_of::<MobContinuitySample>() + 64)
                + 64;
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
                    .map(|s| (s.entry.id, Arc::clone(&s.entry)))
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


pub fn with_continuity_cell<R>(f: impl FnOnce(&RefCell<ClientContinuityRing>) -> R) -> R {
    CLIENT_CONTINUITY.with(f)
}
