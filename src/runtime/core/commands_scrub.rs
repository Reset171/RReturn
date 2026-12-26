use super::super::{Game, LanHost};
use super::capture::*;
use super::disk_persist::*;
use super::policy::*;
use super::restore::*;
use super::restore_client::*;
use super::scrub::*;
use super::scrub_audio::*;
use super::scrub_disk_store::{
    ScrubDiskStats, scrub_disk_clear_all, scrub_disk_clear_world, scrub_disk_limit_bytes,
    scrub_disk_stats, set_scrub_disk_limit_bytes,
};
use super::scrub_hud::scrub_hud_bounds_json;
use super::scrub_perf::*;
use super::scrub_server::*;
use super::scrub_timeline::*;
use super::settings_catalog::UiTab;
use super::settings_ui::{
    request_open_settings_tab, request_open_settings_ui, settings_ui_bounds_json,
};
use super::snapshots::*;
use super::storage::*;
use super::telemetry::*;
use super::types::*;
use super::ui::{save_current_settings, sync_scrub_disk_runtime, sync_scrub_runtime};
use super::ui_snapshot::*;
use horizon_protocol::{
    packets::play::{self, Clientbound as C},
    text::literal,
};
use std::ops::ControlFlow;

pub fn handle_scrub_subcommand(game: &mut Game<'_>, args: &[&str], requester: Option<u128>) -> String {
    if !has_level_4_permission(game, requester) {
        return tr("command.rreturn.no_permission");
    }
    let sub = args.first().copied().unwrap_or("status");
    match sub {
        "on" | "enable" | "1" | "true" => {
            sync_scrub_runtime(game, true);
            save_current_settings(game);
            let state_str = tr("ui.rreturn.on");
            tr_args("command.rreturn.scrub.status", &[&state_str])
        }
        "off" | "disable" | "0" | "false" => {
            sync_scrub_runtime(game, false);
            save_current_settings(game);
            let state_str = tr("ui.rreturn.off");
            tr_args("command.rreturn.scrub.status", &[&state_str])
        }
        "toggle" => {
            let next = with_state(|st| !st.scrub_enabled);
            sync_scrub_runtime(game, next);
            save_current_settings(game);
            let state_str = if next {
                tr("ui.rreturn.on")
            } else {
                tr("ui.rreturn.off")
            };
            tr_args("command.rreturn.scrub.status", &[&state_str])
        }
        "start" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            start_scrub(game);
            "[RReturn] Scrub mode started. Rotate mouse wheel to rewind/advance.".to_owned()
        }
        "step" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            let val: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(-1.0);
            apply_scrub_step_command(val);
            snap_scrub_time_to_target();
            on_frame_render_pre(game, 0.0, 0.0);
            if let Some((curr, min_t, max_t)) = get_scrub_info() {
                format!("[RReturn] Scrub cursor at tick {:.2} (range: {}..{})", curr, min_t, max_t)
            } else {
                "[RReturn] Scrub mode not active.".to_owned()
            }
        }
        "play" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            if !is_scrubbing() {
                start_scrub(game);
            }
            let speed: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(-1.0);
            set_scrub_playback_speed(speed);
            format!("[RReturn] Scrub playback speed set to {:.2}x.", get_scrub_playback_speed())
        }
        "pause" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            set_scrub_playback_speed(0.0);
            "[RReturn] Scrub playback paused.".to_owned()
        }
        "commit" => {
            commit_scrub(game);
            "[RReturn] Scrub committed.".to_owned()
        }
        "cancel" => {
            cancel_scrub(game);
            "[RReturn] Scrub cancelled.".to_owned()
        }
        "continuity" => {
            let json = report_scrub_continuity_json(game);
            mark_telemetry_chat_text(&json);
            json
        }
        "continuity_commit" => {
            let json = last_commit_continuity_json();
            mark_telemetry_chat_text(&json);
            json
        }
        "clear" => {
            if is_scrubbing() {
                cancel_scrub(game);
            }
            with_scrub_ring_mut(|r| r.clear());
            let world_root = if let Some(ref srv) = game.integrated {
                srv.call(|s| {
                    clear_server_scrub();
                    s.world_root.clone()
                })
                .unwrap_or_else(|| game.world_root.clone())
            } else {
                clear_server_scrub();
                game.world_root.clone()
            };
            let _ = scrub_disk_clear_all;
            scrub_disk_clear_world(&world_root);
            clear_reverse_audio_cache();
            "[RReturn] Cleared scrub memory and disk archive.".to_owned()
        }
        "disk" => {
            match args.get(1).copied().unwrap_or("status") {
                "on" | "enable" | "1" | "true" => {
                    sync_scrub_disk_runtime(game, true);
                    save_current_settings(game);
                    "[RReturn] Scrub disk spillover: on.".to_owned()
                }
                "off" | "disable" | "0" | "false" => {
                    sync_scrub_disk_runtime(game, false);
                    save_current_settings(game);
                    "[RReturn] Scrub disk spillover: off.".to_owned()
                }
                "toggle" => {
                    let next = with_state(|st| !st.scrub_disk_enabled);
                    sync_scrub_disk_runtime(game, next);
                    save_current_settings(game);
                    format!(
                        "[RReturn] Scrub disk spillover: {}.",
                        if next { "on" } else { "off" }
                    )
                }
                _ => {
                    let cur = with_state(|st| st.scrub_disk_enabled);
                    format!(
                        "[RReturn] Scrub disk spillover: {}.",
                        if cur { "on" } else { "off" }
                    )
                }
            }
        }
        "disk_limit" => {
            match args.get(1).copied() {
                Some("default" | "reset") => {
                    clear_scrub_disk_limit_kb_override();
                    with_state_mut(|st| {
                        st.scrub_disk_limit_mb = DEFAULT_SCRUB_DISK_LIMIT_MB;
                        sync_scrub_atomics_from_state(st);
                    });
                    save_current_settings(game);
                    format!(
                        "[RReturn] Scrub disk limit reset to default {} MB ({} bytes).",
                        DEFAULT_SCRUB_DISK_LIMIT_MB,
                        scrub_disk_limit_bytes()
                    )
                }
                Some(raw) => {
                    if let Ok(mb) = raw.parse::<i32>() {
                        let clamped = mb.clamp(256, 32768);
                        clear_scrub_disk_limit_kb_override();
                        with_state_mut(|st| {
                            st.scrub_disk_limit_mb = clamped;
                            sync_scrub_atomics_from_state(st);
                        });
                        set_scrub_disk_limit_bytes(clamped as u64 * 1024 * 1024);
                        save_current_settings(game);
                        format!(
                            "[RReturn] Scrub disk limit set to {} MB ({} bytes).",
                            clamped,
                            scrub_disk_limit_bytes()
                        )
                    } else {
                        "[RReturn] Usage: /rreturn scrub disk_limit <256..32768|default>".to_owned()
                    }
                }
                None => {
                    let mb = with_state(|st| st.scrub_disk_limit_mb);
                    format!(
                        "[RReturn] Scrub disk limit: {} MB ({} bytes).",
                        mb,
                        scrub_disk_limit_bytes()
                    )
                }
            }
        }
        "disk_limit_kb" => {
            match args.get(1).copied() {
                Some("clear" | "reset" | "off") => {
                    clear_scrub_disk_limit_kb_override();
                    let mb = with_state(|st| st.scrub_disk_limit_mb.clamp(256, 32768) as u64);
                    set_scrub_disk_limit_bytes(mb * 1024 * 1024);
                    format!(
                        "[RReturn] Scrub disk limit KB override cleared (now {} MB / {} bytes).",
                        mb,
                        scrub_disk_limit_bytes()
                    )
                }
                Some(raw) => {
                    if let Ok(kb) = raw.parse::<u64>() {
                        set_scrub_disk_limit_kb_override(kb);
                        format!(
                            "[RReturn] Scrub disk limit KB override set to {} KB ({} bytes).",
                            kb.max(4),
                            scrub_disk_limit_bytes()
                        )
                    } else {
                        "[RReturn] Usage: /rreturn scrub disk_limit_kb <kb|clear>".to_owned()
                    }
                }
                None => format!(
                    "[RReturn] Scrub disk limit bytes: {}.",
                    scrub_disk_limit_bytes()
                ),
            }
        }
        "history_seconds" | "history" => {
            if let Some(val) = args.get(1).and_then(|s| s.parse::<i32>().ok()) {
                let clamped = val.clamp(30, 1200);
                with_state_mut(|st| {
                    st.scrub_history_seconds = clamped;
                    sync_scrub_atomics_from_state(st);
                });
                save_current_settings(game);
                format!("[RReturn] Scrub RAM history set to {}s.", clamped)
            } else {
                let cur = with_state(|st| st.scrub_history_seconds);
                format!("[RReturn] Scrub RAM history: {}s (range: 30..1200).", cur)
            }
        }
        "status" => {
            let enabled = with_state(|st| st.scrub_enabled);
            let swinging = game.swing.current.is_some();
            let swing_anim = game.swing.animation;
            let p_count = game.particle_count();
            let (s_count, last_sound_vol, last_sound_pitch) = with_scrub_ring(|r| {
                let total: usize = r.frames.iter().map(|f| f.sounds().len()).sum();
                let last = r
                    .frames
                    .iter()
                    .rev()
                    .find_map(|f| f.sounds().last())
                    .map(|s| (s.volume, s.pitch))
                    .unwrap_or((0.0, 0.0));
                (total, last.0, last.1)
            });
            let (tape_frames, tape_voices, tape_rms, tape_dir) = scrub_audio_tape_telemetry();
            let (premat_cached_tick, premat_cache_hits) = scrub_premat_telemetry();
            let preview_cache_hits = scrub_preview_cache_hits();
            let (pool_mobs, pool_ents) = with_scrub_ring(|r| r.entity_pool.pool_live_counts());
            let dropped_max_count = game
                .dropped
                .iter()
                .map(|d| d.stack.count)
                .max()
                .unwrap_or(0);
            let fov = game.view.fov_modifier;
            let walk_dist = game.avatar.walk_dist;
            let day_time = game.world.day_time;
            let rain_level = game.world.weather.rain_level.1;
            let (srv_range, ram_srv_range) = if let Some(server) = &game.integrated {
                server
                    .call(|_| (server_scrub_time_range(), server_scrub_ram_time_range()))
                    .unwrap_or((None, None))
            } else {
                (server_scrub_time_range(), server_scrub_ram_time_range())
            };
            let srv_range = srv_range.unwrap_or((0, 0));
            let disk_st = scrub_disk_stats();
            let disk_enabled = with_state(|st| st.scrub_disk_enabled);
            let disk_limit_mb = with_state(|st| st.scrub_disk_limit_mb);
            let ram_c_range = with_scrub_ring(|r| r.ram_time_range());
            let disk_fields = format_scrub_status_disk_fields(
                &disk_st,
                disk_enabled,
                disk_limit_mb,
                ram_c_range,
                ram_srv_range,
            );
            let playback_speed = get_scrub_playback_speed();
            let render_gt = game.world.game_time;
            let tex_ticks = game.texture_ticks;
            let temp_chunks = preview_temp_chunks_count();
            let eye_h = game.view.eye_height;
            let portal_fx = game.screen_fx.portal;
            let nausea_fx = game.screen_fx.nausea;
            let bolts_n = game.bolts.len();
            let pickups_n = game.pickups.live.len();
            let effects_n = game.potions.effects.list.len();
            let has_title = game.titles.time > 0 || game.titles.overlay_time > 0;
            if let Some((curr, min_t, max_t)) = get_scrub_info() {
                format!(
                    r#"{{"enabled":{},"active":true,"current_time":{:.2},"min_tick":{},"anchor_tick":{},"playback_speed":{:.2},"render_game_time":{},"texture_ticks":{},"preview_temp_chunks":{},"eye_height":{:.3},"portal_fx":{:.3},"nausea_fx":{:.3},"bolts":{},"pickups":{},"effects_count":{},"has_title":{},"audio_tape_frames":{},"audio_tape_voices":{},"audio_tape_rms":{:.4},"audio_tape_dir":{},"last_sound_vol":{:.2},"last_sound_pitch":{:.2},"premat_cached_tick":{},"premat_cache_hits":{},"preview_cache_hits":{},"pool_mobs":{},"pool_ents":{},"dropped_max_count":{},"server_min_tick":{},"server_max_tick":{},"day_time":{},"rain_level":{:.3},"swinging":{},"swing_anim":{:.2},"particles":{},"sounds":{},"fov_modifier":{:.3},"walk_dist":{:.3},{}}}"#,
                    enabled, curr, min_t, max_t, playback_speed, render_gt, tex_ticks, temp_chunks, eye_h, portal_fx, nausea_fx, bolts_n, pickups_n, effects_n, has_title, tape_frames, tape_voices, tape_rms, tape_dir, last_sound_vol, last_sound_pitch, premat_cached_tick, premat_cache_hits, preview_cache_hits, pool_mobs, pool_ents, dropped_max_count, srv_range.0, srv_range.1, day_time, rain_level, swinging, swing_anim, p_count, s_count, fov, walk_dist, disk_fields
                )
            } else {
                let range = with_scrub_ring(|r| r.time_range()).unwrap_or((0, 0));
                format!(
                    r#"{{"enabled":{},"active":false,"min_tick":{},"max_tick":{},"playback_speed":0.00,"render_game_time":{},"texture_ticks":{},"preview_temp_chunks":{},"eye_height":{:.3},"portal_fx":{:.3},"nausea_fx":{:.3},"bolts":{},"pickups":{},"effects_count":{},"has_title":{},"audio_tape_frames":{},"audio_tape_voices":{},"audio_tape_rms":{:.4},"audio_tape_dir":{},"last_sound_vol":{:.2},"last_sound_pitch":{:.2},"premat_cached_tick":{},"premat_cache_hits":{},"preview_cache_hits":{},"pool_mobs":{},"pool_ents":{},"dropped_max_count":{},"server_min_tick":{},"server_max_tick":{},"day_time":{},"rain_level":{:.3},"swinging":{},"swing_anim":{:.2},"particles":{},"sounds":{},"fov_modifier":{:.3},"walk_dist":{:.3},{}}}"#,
                    enabled, range.0, range.1, render_gt, tex_ticks, temp_chunks, eye_h, portal_fx, nausea_fx, bolts_n, pickups_n, effects_n, has_title, tape_frames, tape_voices, tape_rms, tape_dir, last_sound_vol, last_sound_pitch, premat_cached_tick, premat_cache_hits, preview_cache_hits, pool_mobs, pool_ents, dropped_max_count, srv_range.0, srv_range.1, day_time, rain_level, swinging, swing_anim, p_count, s_count, fov, walk_dist, disk_fields
                )
            }
        }
        "seek" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            let secs: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(-1.0);
            if !is_scrubbing() {
                start_scrub(game);
            }
            step_scrub_ticks(secs * 20.0);
            snap_scrub_time_to_target();
            on_frame_render_pre(game, 0.0, 0.0);
            if let Some((curr, min_t, max_t)) = get_scrub_info() {
                format!(
                    "[RReturn] Scrubbed preview by {:.1}s to tick {:.2} ({}..{}).",
                    secs, curr, min_t, max_t
                )
            } else {
                "[RReturn] Scrub mode not active.".to_owned()
            }
        }
        "seek_ticks" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            let ticks: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(-20.0);
            if !is_scrubbing() {
                start_scrub(game);
            }
            step_scrub_ticks(ticks);
            snap_scrub_time_to_target();
            on_frame_render_pre(game, 0.0, 0.0);
            if let Some((curr, min_t, max_t)) = get_scrub_info() {
                format!(
                    "[RReturn] Scrubbed preview by {:.0} ticks to tick {:.2} ({}..{}).",
                    ticks, curr, min_t, max_t
                )
            } else {
                "[RReturn] Scrub mode not active.".to_owned()
            }
        }
        "rewind" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            let secs: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5.0);
            start_scrub(game);
            let ticks = secs * 20.0;
            step_scrub_ticks(-ticks);
            snap_scrub_time_to_target();
            on_frame_render_pre(game, 0.0, 0.0);
            commit_scrub(game);
            format!("[RReturn] Scrubbed back by {:.1} seconds.", secs)
        }
        "rewind_ticks" => {
            if !with_state(|st| st.scrub_enabled) {
                return tr("command.rreturn.scrub.disabled");
            }
            let ticks: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(20.0);
            start_scrub(game);
            step_scrub_ticks(-ticks);
            snap_scrub_time_to_target();
            on_frame_render_pre(game, 0.0, 0.0);
            commit_scrub(game);
            format!("[RReturn] Scrubbed back by {:.0} ticks.", ticks)
        }
        "policy" => {
            let psub = args.get(1).copied().unwrap_or("get");
            match psub {
                "get" => {
                    let pol = with_state(|st| st.scrub_policy.to_json());
                    serde_json::to_string_pretty(&pol).unwrap_or_else(|_| "{}".to_owned())
                }
                "set" => {
                    let key = args.get(2).copied().unwrap_or("");
                    let val = match args.get(3).copied().unwrap_or("").to_ascii_lowercase().as_str() {
                        "true" | "1" | "on" => Some(true),
                        "false" | "0" | "off" => Some(false),
                        _ => None,
                    };
                    if key.is_empty() || val.is_none() {
                        return "[RReturn] Usage: /rreturn scrub policy set <field> <true|false>".to_owned();
                    }
                    let ok = with_state_mut(|st| st.scrub_policy.set_field(key, val.unwrap()));
                    if ok {
                        save_current_settings(game);
                        format!("[RReturn] Scrub policy '{}' set to {}.", key, val.unwrap())
                    } else {
                        format!("[RReturn] Unknown scrub policy field '{}'.", key)
                    }
                }
                "reset" => {
                    with_state_mut(|st| st.scrub_policy = RollbackPolicy::default());
                    save_current_settings(game);
                    "[RReturn] Scrub policy reset to deterministic defaults.".to_owned()
                }
                _ => "[RReturn] Usage: /rreturn scrub policy <get|set|reset> [field] [value]".to_owned(),
            }
        }
        "sensitivity" | "sens" => {
            if let Some(val) = args.get(1).and_then(|s| s.parse::<i32>().ok()) {
                let clamped = val.clamp(5, 40);
                with_state_mut(|st| {
                    st.scrub_wheel_sensitivity = clamped;
                    sync_scrub_atomics_from_state(st);
                });
                save_current_settings(game);
                format!("[RReturn] Scrub wheel sensitivity set to {}.", clamped)
            } else {
                let cur = with_state(|st| st.scrub_wheel_sensitivity);
                format!("[RReturn] Scrub wheel sensitivity: {} (range: 5..40).", cur)
            }
        }
        _ => "[RReturn] Usage: /rreturn scrub [on|off|toggle|start|step <N>|commit|cancel|clear|status|rewind <sec>|sensitivity <5..40>|disk <on|off|toggle|status>|disk_limit <MB|default>|policy ...]".to_owned(),
    }
}

fn format_scrub_status_disk_fields(
    disk: &ScrubDiskStats,
    disk_enabled: bool,
    limit_mb: i32,
    ram_c: Option<(i64, i64)>,
    ram_s: Option<(i64, i64)>,
) -> String {
    format!(
        r#""scrub_disk_enabled":{},"scrub_disk_limit_mb":{},"disk_limit_bytes":{},"disk_bytes":{},"disk_raw_bytes":{},"disk_segments":{},"disk_client_segments":{},"disk_server_segments":{},"disk_min_tick":{},"disk_max_tick":{},"disk_server_min_tick":{},"disk_server_max_tick":{},"ram_min_tick":{},"ram_max_tick":{},"ram_server_min_tick":{},"ram_server_max_tick":{}"#,
        disk_enabled,
        limit_mb,
        disk.limit_bytes,
        disk.used_bytes,
        disk.raw_bytes,
        disk.client_segments + disk.server_segments,
        disk.client_segments,
        disk.server_segments,
        disk.client_min_tick.unwrap_or(-1),
        disk.client_max_tick.unwrap_or(-1),
        disk.server_min_tick.unwrap_or(-1),
        disk.server_max_tick.unwrap_or(-1),
        ram_c.map(|r| r.0).unwrap_or(-1),
        ram_c.map(|r| r.1).unwrap_or(-1),
        ram_s.map(|r| r.0).unwrap_or(-1),
        ram_s.map(|r| r.1).unwrap_or(-1),
    )
}
