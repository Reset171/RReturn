use super::super::Game;
use super::settings_ui_draw::{
    draw_rounded_border, draw_rounded_rect, draw_soft_shadow, UI_AMBER, UI_GREEN, UI_RED,
    UI_TEXT_PRI, UI_TEXT_SEC,
};
use super::types::{status_hud_enabled, tr};
use horizon_client::hud::HudBatch;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, OnceLock,
};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusOpKind {
    Save,
    Rollback,
    DeathRollback,
}

impl StatusOpKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Save => "save",
            Self::Rollback => "rollback",
            Self::DeathRollback => "death_rollback",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusOpPhase {
    Running,
    Done,
    Failed,
}

impl StatusOpPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

struct StatusHudRecord {
    kind: StatusOpKind,
    phase: StatusOpPhase,
    started_at: Instant,
    finished_at: Option<Instant>,
    duration_ms: f64,
    last_rect: [f32; 4],
}

const STATUS_HUD_HOLD_SEC: f32 = 2.2;
const STATUS_HUD_FADE_SEC: f32 = 0.4;
const STATUS_HUD_MAX_RUNNING_SEC: f32 = 30.0;

static STATUS_HUD_ACTIVE: AtomicBool = AtomicBool::new(false);
static STATUS_HUD_LOCK: OnceLock<Mutex<Option<StatusHudRecord>>> = OnceLock::new();

fn status_hud_lock() -> &'static Mutex<Option<StatusHudRecord>> {
    STATUS_HUD_LOCK.get_or_init(|| Mutex::new(None))
}

pub fn clear_status_hud() {
    STATUS_HUD_ACTIVE.store(false, Ordering::Release);
    if let Ok(mut g) = status_hud_lock().lock() {
        *g = None;
    }
}

pub fn status_hud_begin(kind: StatusOpKind) {
    if !status_hud_enabled() {
        return;
    }
    if let Ok(mut g) = status_hud_lock().lock() {
        *g = Some(StatusHudRecord {
            kind,
            phase: StatusOpPhase::Running,
            started_at: Instant::now(),
            finished_at: None,
            duration_ms: 0.0,
            last_rect: [0.0; 4],
        });
        STATUS_HUD_ACTIVE.store(true, Ordering::Release);
    }
}

pub fn status_hud_finish(ok: bool) {
    if !STATUS_HUD_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    if let Ok(mut g) = status_hud_lock().lock()
        && let Some(rec) = g.as_mut()
        && rec.phase == StatusOpPhase::Running
    {
        rec.duration_ms = rec.started_at.elapsed().as_secs_f64() * 1000.0;
        rec.phase = if ok {
            StatusOpPhase::Done
        } else {
            StatusOpPhase::Failed
        };
        rec.finished_at = Some(Instant::now());
    }
}

pub fn status_hud_finish_or_record(kind: StatusOpKind, ok: bool, fallback_ms: f64) {
    if !status_hud_enabled() {
        return;
    }
    if let Ok(mut g) = status_hud_lock().lock() {
        if let Some(rec) = g.as_mut()
            && rec.phase == StatusOpPhase::Running
        {
            rec.duration_ms = rec.started_at.elapsed().as_secs_f64() * 1000.0;
            rec.phase = if ok {
                StatusOpPhase::Done
            } else {
                StatusOpPhase::Failed
            };
            rec.finished_at = Some(Instant::now());
            return;
        }
        let now = Instant::now();
        *g = Some(StatusHudRecord {
            kind,
            phase: if ok {
                StatusOpPhase::Done
            } else {
                StatusOpPhase::Failed
            },
            started_at: now,
            finished_at: Some(now),
            duration_ms: fallback_ms.max(0.0),
            last_rect: [0.0; 4],
        });
        STATUS_HUD_ACTIVE.store(true, Ordering::Release);
    }
}

fn scale_argb_alpha(argb: u32, alpha: f32) -> u32 {
    let [a, r, g, b] = argb.to_be_bytes();
    let na = ((a as f32) * alpha.clamp(0.0, 1.0)).round() as u8;
    u32::from_be_bytes([na, r, g, b])
}

fn status_hud_label(kind: StatusOpKind, phase: StatusOpPhase) -> String {
    match (kind, phase) {
        (StatusOpKind::Save, StatusOpPhase::Running) => tr("rreturn.hud.status.save_running"),
        (StatusOpKind::Save, StatusOpPhase::Done) => tr("rreturn.hud.status.save_done"),
        (StatusOpKind::Save, StatusOpPhase::Failed) => tr("rreturn.hud.status.save_failed"),
        (StatusOpKind::Rollback, StatusOpPhase::Running) => tr("rreturn.hud.status.load_running"),
        (StatusOpKind::Rollback, StatusOpPhase::Done) => tr("rreturn.hud.status.load_done"),
        (StatusOpKind::Rollback, StatusOpPhase::Failed) => tr("rreturn.hud.status.load_failed"),
        (StatusOpKind::DeathRollback, StatusOpPhase::Running) => {
            tr("rreturn.hud.status.death_running")
        }
        (StatusOpKind::DeathRollback, StatusOpPhase::Done) => tr("rreturn.hud.status.death_done"),
        (StatusOpKind::DeathRollback, StatusOpPhase::Failed) => {
            tr("rreturn.hud.status.load_failed")
        }
    }
}

fn format_status_ms(ms: f64) -> String {
    let unit = tr("rreturn.hud.status.unit_ms");
    if ms < 10.0 {
        format!("{:.1} {}", ms.max(0.0), unit)
    } else {
        format!("{} {}", ms.round().max(0.0) as u64, unit)
    }
}

pub fn status_hud_state_json() -> serde_json::Value {
    let enabled = status_hud_enabled();
    if !enabled || !STATUS_HUD_ACTIVE.load(Ordering::Acquire) {
        return serde_json::json!({
            "enabled": enabled,
            "visible": false,
            "phase": "idle",
            "kind": serde_json::Value::Null,
            "elapsed_ms": 0.0,
            "rect": [0.0, 0.0, 0.0, 0.0],
        });
    }
    let snap = status_hud_lock().lock().ok().and_then(|g| {
        g.as_ref().map(|r| {
            let ms = match r.phase {
                StatusOpPhase::Running => r.started_at.elapsed().as_secs_f64() * 1000.0,
                StatusOpPhase::Done | StatusOpPhase::Failed => r.duration_ms,
            };
            let visible = match r.finished_at {
                Some(fin) => fin.elapsed().as_secs_f32() < STATUS_HUD_HOLD_SEC + STATUS_HUD_FADE_SEC,
                None => r.started_at.elapsed().as_secs_f32() < STATUS_HUD_MAX_RUNNING_SEC,
            };
            (r.kind, r.phase, ms, visible, r.last_rect)
        })
    });
    match snap {
        Some((kind, phase, ms, visible, rect)) => serde_json::json!({
            "enabled": enabled,
            "visible": visible,
            "phase": phase.as_str(),
            "kind": kind.as_str(),
            "elapsed_ms": (ms * 10.0).round() / 10.0,
            "rect": rect,
        }),
        None => serde_json::json!({
            "enabled": enabled,
            "visible": false,
            "phase": "idle",
            "kind": serde_json::Value::Null,
            "elapsed_ms": 0.0,
            "rect": [0.0, 0.0, 0.0, 0.0],
        }),
    }
}

pub fn draw_status_hud(game: &Game<'_>, draw: &mut HudBatch) {
    if !status_hud_enabled() || !STATUS_HUD_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    if game.title.is_some() || game.player.is_none() {
        return;
    }

    let snapshot = {
        let Ok(mut guard) = status_hud_lock().lock() else {
            return;
        };
        let Some(rec) = guard.as_ref() else {
            STATUS_HUD_ACTIVE.store(false, Ordering::Release);
            return;
        };
        let (alpha, elapsed_ms, running_sec) = match rec.phase {
            StatusOpPhase::Running => {
                let sec = rec.started_at.elapsed().as_secs_f32();
                if sec >= STATUS_HUD_MAX_RUNNING_SEC {
                    *guard = None;
                    STATUS_HUD_ACTIVE.store(false, Ordering::Release);
                    return;
                }
                (1.0f32, f64::from(sec) * 1000.0, sec)
            }
            StatusOpPhase::Done | StatusOpPhase::Failed => {
                let fin = rec.finished_at.map_or(0.0, |t| t.elapsed().as_secs_f32());
                if fin >= STATUS_HUD_HOLD_SEC + STATUS_HUD_FADE_SEC {
                    *guard = None;
                    STATUS_HUD_ACTIVE.store(false, Ordering::Release);
                    return;
                }
                let a = if fin <= STATUS_HUD_HOLD_SEC {
                    1.0
                } else {
                    1.0 - ((fin - STATUS_HUD_HOLD_SEC) / STATUS_HUD_FADE_SEC).clamp(0.0, 1.0)
                };
                (a, rec.duration_ms, 0.0)
            }
        };
        (rec.kind, rec.phase, alpha, elapsed_ms, running_sec)
    };

    let (kind, phase, alpha, elapsed_ms, running_sec) = snapshot;
    if alpha <= 0.02 {
        return;
    }

    let [sw, _sh] = game.native_size(draw);
    if sw < 120.0 {
        return;
    }

    let label = status_hud_label(kind, phase);
    let time_str = format_status_ms(elapsed_ms);
    let label_w = game.native_text_width(draw, &label);
    let time_w = game.native_text_width(draw, &time_str);

    let pad_l = 10.0f32;
    let dot_d = 6.0f32;
    let gap_dot = 7.0f32;
    let gap_time = 9.0f32;
    let pad_r = 10.0f32;
    let h = 22.0f32;
    let w = (pad_l + dot_d + gap_dot + label_w + gap_time + time_w + pad_r)
        .ceil()
        .clamp(112.0, (sw - 20.0).max(112.0));
    let x = (sw - w - 10.0).round();
    let y = 10.0f32;
    let rect = [x, y, w, h];

    if let Ok(mut guard) = status_hud_lock().lock()
        && let Some(rec) = guard.as_mut()
    {
        rec.last_rect = rect;
    }

    let accent = match phase {
        StatusOpPhase::Running => UI_AMBER,
        StatusOpPhase::Done => UI_GREEN,
        StatusOpPhase::Failed => UI_RED,
    };

    if alpha >= 0.35 {
        draw_soft_shadow(game, draw, rect, 7.0, 2);
    }
    let bg = scale_argb_alpha(0xE611_141C, alpha);
    let border = scale_argb_alpha((accent & 0x00FF_FFFF) | 0x5800_0000, alpha);
    draw_rounded_rect(game, draw, rect, 7.0, bg);
    draw_rounded_border(game, draw, rect, 7.0, border);

    // Status dot (pulses softly while running)
    let dot_alpha = if phase == StatusOpPhase::Running {
        let wave = 0.5 + 0.5 * (running_sec * 9.0).sin();
        alpha * (0.45 + 0.55 * wave)
    } else {
        alpha
    };
    let dot_x = (x + pad_l).round();
    let dot_y = (y + (h - dot_d) * 0.5).round();
    draw_rounded_rect(
        game,
        draw,
        [dot_x - 1.0, dot_y - 1.0, dot_d + 2.0, dot_d + 2.0],
        4.0,
        scale_argb_alpha((accent & 0x00FF_FFFF) | 0x3600_0000, dot_alpha),
    );
    draw_rounded_rect(
        game,
        draw,
        [dot_x, dot_y, dot_d, dot_d],
        3.0,
        scale_argb_alpha(accent, dot_alpha),
    );

    // Primary label and right-aligned tabular elapsed ms
    let text_y = (y + (h - 8.0) * 0.5).round();
    let text_x = (dot_x + dot_d + gap_dot).round();
    game.native_text(
        draw,
        &label,
        [text_x, text_y],
        scale_argb_alpha(UI_TEXT_PRI, alpha),
        false,
    );
    let time_x = (x + w - pad_r - time_w).round();
    game.native_text(
        draw,
        &time_str,
        [time_x, text_y],
        scale_argb_alpha(UI_TEXT_SEC, alpha),
        false,
    );

    // Thin bottom progress / completion accent bar
    let bar_inset = 7.0f32;
    let bar_w = (w - bar_inset * 2.0).max(8.0);
    let bar_y = y + h - 2.0;
    if phase == StatusOpPhase::Running {
        game.native_fill(
            draw,
            [x + bar_inset, bar_y, bar_w, 1.0],
            scale_argb_alpha(0x24FF_FFFF, alpha),
        );
        let seg_w = (bar_w * 0.34).clamp(16.0, bar_w);
        let cycle = (running_sec * 1.45) % 1.0;
        let travel = (bar_w - seg_w).max(0.0);
        let seg_x = x + bar_inset + travel * (0.5 - 0.5 * (cycle * std::f32::consts::TAU).cos());
        game.native_fill(
            draw,
            [seg_x.round(), bar_y, seg_w.round(), 1.5],
            scale_argb_alpha(accent, alpha),
        );
    } else {
        game.native_fill(
            draw,
            [x + bar_inset, bar_y, bar_w, 1.0],
            scale_argb_alpha((accent & 0x00FF_FFFF) | 0x9900_0000, alpha),
        );
    }
}
