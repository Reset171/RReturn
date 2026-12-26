use super::super::{
    Dim, ExperienceOrb, FallingBlock, Game, ItemEntity, Mob,
    commands::OtherEntity,
    dragon::Crystal,
    game_mode::mode_from_id,
};
use super::policy::RollbackPolicy;
use super::restore::apply_timeline_snapshot_on_server;
use super::restore_client::apply_client_level_rollback;
use super::scrub_audio::{reset_scrub_audio_tape, stream_scrub_audio_frame};
use super::scrub_disk_store::{scrub_disk_prefetch_client, scrub_disk_truncate_after};
use super::scrub_hud::*;
use super::scrub_interpolate::{
    apply_block_rewind_to_game, apply_interpolated_poses_to_game, clear_preview_temp_chunks,
    reset_scrub_preview_cache_hits, reset_scrub_ui_preview_cache,
};
use super::scrub_perf::*;
use super::scrub_server::{
    cancel_pre_materialize_target, materialize_server_scrub, pre_materialize_server_scrub,
    release_pre_materialize_in_flight, request_pre_materialize_target, server_scrub_time_range,
    truncate_server_scrub_after,
};
use super::scrub_timeline::{with_scrub_ring, with_scrub_ring_mut};
use super::scrub_visual_fx::{
    capture_client_visual_fx, restore_client_visual_fx_exact, ClientVisualFxSnapshot,
};
use super::snapshots::{BreathSnapshot, DragonSnapshot, RocketSnapshot, TridentSnapshot};
use super::types::*;
use super::ui_snapshot::*;
use horizon_client::{
    block_entity_anim::BlockEntityAnims,
    boss_overlay::BossOverlay,
    chunk::Chunk,
    containers::BlockEntity,
    entities::{ArmorStand, Cushion, Experience, ItemFrame, Painting},
    fast_hash::FxHashMap,
    items::ItemStack,
    lan::abilities::PlayerAbilities,
    world::Weather,
    worldborder::WorldBorder,
};
use horizon_gameplay::{
    boats::Boat,
    minecarts::Minecart,
    tnt::PrimedTnt,
};
use horizon_protocol::packets::play::{self, Clientbound as C};
use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;


use super::scrub_anchor::*;

const SCRUB_SPEED_STEPS: &[f64] = &[
    -4.0, -2.0, -1.0, -0.5, -0.25, 0.0, 0.25, 0.5, 1.0, 2.0, 4.0,
];

pub struct ScrubSession {
    pub active: bool,
    pub anchor_tick: i64,
    pub min_tick: i64,
    pub current_time: f64,
    pub target_time: f64,
    pub prev_applied_time: f64,
    pub playback_speed: f64,
    pub last_frame_time: Option<Instant>,
    pub last_scroll_time: Option<Instant>,
    pub scroll_velocity: f64,
    pub jog_accel: f64,
    pub start_time: Option<Instant>,
    pub applied_block_tick: i64,
    pub was_frozen_before_scrub: bool,
    pub server_was_frozen_before_scrub: bool,
}

impl Default for ScrubSession {
    fn default() -> Self {
        Self {
            active: false,
            anchor_tick: 0,
            min_tick: 0,
            current_time: 0.0,
            target_time: 0.0,
            prev_applied_time: 0.0,
            playback_speed: 0.0,
            last_frame_time: None,
            last_scroll_time: None,
            scroll_velocity: 0.0,
            jog_accel: 1.0,
            start_time: None,
            applied_block_tick: 0,
            was_frozen_before_scrub: false,
            server_was_frozen_before_scrub: false,
        }
    }
}

static SESSION: OnceLock<Mutex<ScrubSession>> = OnceLock::new();
pub static SCRUB_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn session_lock() -> &'static Mutex<ScrubSession> {
    SESSION.get_or_init(|| Mutex::new(ScrubSession::default()))
}

pub fn is_scrubbing() -> bool {
    SCRUB_ACTIVE.load(std::sync::atomic::Ordering::Acquire)
}

pub fn snap_scrub_time_to_target() {
    if let Ok(mut s) = session_lock().lock() {
        s.current_time = s.target_time;
    }
}

pub fn is_held_scrub(min_ms: u128) -> bool {
    let s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return false,
    };
    if !s.active {
        return false;
    }
    s.start_time
        .map(|t| t.elapsed().as_millis() >= min_ms)
        .unwrap_or(false)
}

pub fn get_scrub_info() -> Option<(f64, i64, i64)> {
    let s = session_lock().lock().ok()?;
    if !s.active {
        return None;
    }
    Some((s.current_time, s.min_tick, s.anchor_tick))
}

pub fn get_scrub_playback_speed() -> f64 {
    session_lock()
        .lock()
        .ok()
        .filter(|s| s.active)
        .map_or(0.0, |s| s.playback_speed)
}

pub fn set_scrub_playback_speed(speed: f64) {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    let clamped = if speed.is_finite() {
        speed.clamp(-8.0, 8.0)
    } else {
        0.0
    };
    s.playback_speed = if clamped.abs() < 1e-4 { 0.0 } else { clamped };
    s.target_time = s.current_time;
    s.last_frame_time = Some(Instant::now());
}

pub fn toggle_scrub_playback() {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    if s.playback_speed.abs() > 1e-4 {
        s.playback_speed = 0.0;
    } else if s.current_time <= s.min_tick as f64 + 0.05 {
        s.playback_speed = 1.0;
    } else {
        s.playback_speed = -1.0;
    }
    s.target_time = s.current_time;
    s.last_frame_time = Some(Instant::now());
}

pub fn scrub_jkl_action(dir: i32) {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    s.playback_speed = match dir {
        d if d < 0 => {
            if s.playback_speed >= -0.05 {
                -1.0
            } else if s.playback_speed > -1.5 {
                -2.0
            } else {
                -4.0
            }
        }
        d if d > 0 => {
            if s.playback_speed <= 0.05 {
                1.0
            } else if s.playback_speed < 1.5 {
                2.0
            } else {
                4.0
            }
        }
        _ => 0.0,
    };
    s.target_time = s.current_time;
    s.last_frame_time = Some(Instant::now());
}

pub fn step_scrub_playback_speed(delta: i32) {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    let cur = s.playback_speed;
    let idx = SCRUB_SPEED_STEPS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - cur).abs().total_cmp(&(*b - cur).abs()))
        .map_or(5, |(i, _)| i);
    let next_idx = (idx as isize + delta as isize).clamp(0, (SCRUB_SPEED_STEPS.len() - 1) as isize)
        as usize;
    s.playback_speed = SCRUB_SPEED_STEPS[next_idx];
    s.target_time = s.current_time;
    s.last_frame_time = Some(Instant::now());
}

pub fn step_scrub_ticks(ticks: f64) {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    s.playback_speed = 0.0;
    s.target_time = (s.target_time + ticks).clamp(s.min_tick as f64, s.anchor_tick as f64);
}

pub fn set_scrub_target_fraction(frac: f64, snap_now: bool) {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    s.playback_speed = 0.0;
    let span = (s.anchor_tick - s.min_tick).max(1) as f64;
    let target = (s.min_tick as f64 + span * frac.clamp(0.0, 1.0))
        .clamp(s.min_tick as f64, s.anchor_tick as f64);
    s.target_time = target;
    if snap_now {
        s.current_time = target;
    }
}

pub fn ensure_scrub_pointer_free(game: &mut Game<'_>) {
    game.rreturn_clear_regrab_on_refocus();
    if game.rreturn_pointer_captured() {
        game.capture(false);
    }
}

pub fn sync_pointer_capture_after_scrub(game: &mut Game<'_>) {
    let want_capture = game.screen == super::super::Screen::Playing
        && !game.screen_over_playing()
        && game.title.is_none();
    if want_capture != game.rreturn_pointer_captured() {
        game.capture(want_capture);
    }
}

pub fn apply_scrub_wheel_delta(wheel_y: f64) -> bool {
    if !with_state(|st| st.scrub_enabled) {
        return false;
    }
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return false,
    };
    if !s.active {
        return false;
    }
    if wheel_y.abs() <= 1e-6 {
        return true;
    }

    s.playback_speed = 0.0;
    let now = Instant::now();
    let dt_sec = s
        .last_scroll_time
        .map_or(0.25, |prev| now.duration_since(prev).as_secs_f64().clamp(0.001, 1.0));
    s.scroll_velocity = (s.scroll_velocity * (-6.5 * dt_sec).exp()
        + wheel_y.abs().min(3.0) * 0.65)
        .min(15.0);
    s.jog_accel = (1.0 + s.scroll_velocity).clamp(1.0, 16.0);
    s.last_scroll_time = Some(now);

    let step = wheel_y * s.jog_accel * scrub_wheel_sens_factor();
    s.target_time = (s.target_time + step).clamp(s.min_tick as f64, s.anchor_tick as f64);
    true
}

/// Apply a programmatic `/rreturn scrub step` delta without wall-clock scroll acceleration.
pub fn apply_scrub_step_command(delta: f64) -> bool {
    if !with_state(|st| st.scrub_enabled) {
        return false;
    }
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return false,
    };
    if !s.active {
        return false;
    }
    s.playback_speed = 0.0;
    s.last_scroll_time = None;
    s.scroll_velocity = 0.0;
    s.jog_accel = 1.0;
    if delta.abs() <= 1e-6 {
        return true;
    }
    let step = delta * scrub_wheel_sens_factor();
    s.target_time = (s.target_time + step).clamp(s.min_tick as f64, s.anchor_tick as f64);
    true
}

pub fn on_mouse_scroll(_game: &mut Game<'_>, scroll: [f64; 2], accumulated: [i32; 2]) -> bool {
    if !with_state(|st| st.scrub_enabled) || !is_scrubbing() {
        return false;
    }
    let wheel_y = if scroll[1].abs() > 1e-4 {
        scroll[1]
    } else if accumulated[1] != 0 {
        f64::from(accumulated[1])
    } else {
        return true;
    };
    apply_scrub_wheel_delta(wheel_y)
}

pub fn on_frame_render_pre(game: &mut Game<'_>, _world_partial: f32, _partial: f32) {
    if !with_state(|st| st.scrub_enabled) {
        return;
    }
    if is_scrubbing() {
        ensure_scrub_pointer_free(game);
    }
    sync_scrub_hud_drag(game);
    if let Some(action) = take_pending_scrub_hud_action() {
        match action {
            ScrubHudAction::Apply => {
                commit_scrub(game);
                return;
            }
            ScrubHudAction::Cancel => {
                cancel_scrub(game);
                return;
            }
            ScrubHudAction::Reverse => scrub_jkl_action(-1),
            ScrubHudAction::TogglePlay => toggle_scrub_playback(),
            ScrubHudAction::Forward => scrub_jkl_action(1),
        }
    }
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }

    let now = Instant::now();
    let dt_sec = s
        .last_frame_time
        .map_or(0.0, |prev| now.duration_since(prev).as_secs_f64().clamp(0.0, 0.1));
    s.last_frame_time = Some(now);
    if dt_sec > 0.0 && s.scroll_velocity > 0.0 {
        s.scroll_velocity *= (-8.0 * dt_sec).exp();
        if s.scroll_velocity < 0.01 {
            s.scroll_velocity = 0.0;
        }
        s.jog_accel = (1.0 + s.scroll_velocity).clamp(1.0, 16.0);
    }

    let min_f = s.min_tick as f64;
    let max_f = s.anchor_tick as f64;
    if s.playback_speed.abs() > 1e-4 {
        let next = (s.target_time + s.playback_speed * 20.0 * dt_sec).clamp(min_f, max_f);
        s.target_time = next;
        s.current_time = next;
        if (s.playback_speed < 0.0 && next <= min_f + 1e-6)
            || (s.playback_speed > 0.0 && next >= max_f - 1e-6)
        {
            s.playback_speed = 0.0;
        }
    } else {
        let diff = s.target_time - s.current_time;
        if diff.abs() > 1e-3 {
            let blend = if dt_sec > 1e-6 {
                1.0 - (-22.0 * dt_sec).exp()
            } else {
                0.35
            };
            s.current_time += diff * blend;
        } else {
            s.current_time = s.target_time;
        }
    }

    let prev_t = s.prev_applied_time;
    let target_t = s.current_time;
    s.prev_applied_time = target_t;
    let anchor_tick = s.anchor_tick;
    let min_tick = s.min_tick;
    let playback_speed = s.playback_speed;
    let settled = s.playback_speed.abs() <= 1e-4 && (s.target_time - s.current_time).abs() < 0.05;
    let old_applied = s.applied_block_tick;
    let new_applied = target_t.round() as i64;
    s.applied_block_tick = new_applied;
    drop(s);

    let prev_dim = game.dim;
    let t_frame_start = std::time::Instant::now();
    let p_timings = apply_interpolated_poses_to_game(game, target_t);
    let new_dim = game.dim;
    let mut block_rewind_us = 0;
    if old_applied != new_applied || prev_dim != new_dim {
        let effective_from = if prev_dim != new_dim {
            with_scrub_ring(|ring| {
                ring.dim_snapshot_ticks
                    .get(&new_dim)
                    .copied()
                    .or_else(|| ring.find_last_dim_tick(new_dim))
            })
            .unwrap_or(new_applied)
        } else {
            old_applied
        };
        let t_br_0 = std::time::Instant::now();
        apply_block_rewind_to_game(game, effective_from, new_applied);
        block_rewind_us = t_br_0.elapsed().as_micros() as u64;
        api_preview_scrub_custom_tick(new_applied);
        api_on_scrub_seek(
            anchor_tick,
            target_t,
            min_tick,
            anchor_tick,
            playback_speed.abs() > 1e-4,
            playback_speed,
        );
    }
    stream_scrub_audio_frame(game, prev_t, target_t, dt_sec);
    if new_applied < anchor_tick
        && let Some(server) = &game.integrated
    {
        let should_send = LAST_PREMAT_SENT.with(|cell| {
            let (last_tick, last_at) = *cell.borrow();
            (settled && new_applied != last_tick)
                || (new_applied.abs_diff(last_tick) >= 4
                    && last_at.is_none_or(|t| t.elapsed().as_millis() >= 90))
        });
        if should_send && request_pre_materialize_target(new_applied) {
            if server.post(move |srv| {
                pre_materialize_server_scrub(srv, new_applied);
            }) {
                LAST_PREMAT_SENT.with(|cell| *cell.borrow_mut() = (new_applied, Some(now)));
            } else {
                release_pre_materialize_in_flight();
            }
        }
        let should_lan_env = LAST_LAN_ENV_SENT.with(|cell| {
            let (last_t, last_at) = *cell.borrow();
            new_applied != last_t && last_at.is_none_or(|t| t.elapsed().as_millis() >= 100)
        });
        if should_lan_env && server.published().is_some() {
            let preview_gt = game.world.game_time;
            let preview_day = game.world.day_time;
            let preview_rain = game.world.weather.rain_level.1;
            let preview_thunder = game.world.weather.thunder_level.1;
            if server.post(move |srv| {
                broadcast_remote_guest_preview_env(
                    srv,
                    preview_gt,
                    preview_day,
                    preview_rain,
                    preview_thunder,
                    0.0,
                );
            }) {
                LAST_LAN_ENV_SENT.with(|cell| *cell.borrow_mut() = (new_applied, Some(now)));
            }
        }
    }
    let total_render_us = t_frame_start.elapsed().as_micros() as u64;
    record_frame_render_perf(
        total_render_us,
        p_timings.lookup_us,
        p_timings.clone_us,
        p_timings.mob_lerp_us,
        p_timings.particles_us,
        block_rewind_us,
        p_timings.be_anims_us,
    );
}
