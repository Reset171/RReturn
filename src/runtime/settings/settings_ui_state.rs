use super::super::{Game, Screen};
use super::hooks_input::clear_suppress_screen_char;
use super::policy::{OverrideValue, PlayerProfileOverrides, RollbackPolicy};
use super::scrub::{apply_scrub_wheel_delta, is_scrubbing};
use super::scrub_hud::{
    consume_scrub_hud_release, handle_scrub_hud_mouse_pressed, handle_scrub_hud_mouse_released,
};
use super::settings_catalog::{
    count_tab_policies, read_bool_setting, read_slider_setting, write_bool_setting,
    write_slider_setting, UiGroup, UiTab, SETTINGS_CATALOG,
};
use super::settings_ui_draw::*;
use super::settings_ui_icons::{draw_ui_icon, draw_ui_icon_sized, UiIcon};
use super::settings_ui_players::{collect_listed_uuids, draw_players_tab};
use super::settings_ui_branch_ops::{flush_slot_ui_ops, refresh_slots_from_server};
use super::settings_ui_tabs::{draw_grouped_tab, draw_search_tab, draw_system_tab};
use super::types::*;
use super::ui::{
    load_global_settings, save_current_settings, save_global_settings, sync_scrub_disk_runtime,
    sync_scrub_runtime,
};
use horizon_client::hud::{HudAtlas, HudBatch};
use horizon_client::mod_list::ModList;
use std::cell::RefCell;
use std::time::Instant;

thread_local! {
    static UI_STATE: RefCell<SettingsUiState> = RefCell::new(SettingsUiState::default());
}

pub fn is_world_settings_ui_open(game: &Game<'_>) -> bool {
    game.mod_screen() == Some(MOD_ID)
}

pub fn is_global_modal_open() -> bool {
    UI_STATE.with(|cell| cell.borrow().global_modal_open)
}

pub fn is_settings_ui_open(game: &Game<'_>) -> bool {
    is_world_settings_ui_open(game) || (game.screen == Screen::Options && is_global_modal_open())
}

pub fn sync_settings_player_heads(game: &mut Game<'_>) {
    if !is_world_settings_ui_open(game) {
        return;
    }
    let active_players = UI_STATE.with(|cell| cell.borrow().active_tab == UiTab::Players);
    if !active_players {
        return;
    }
    let uuids = with_state(collect_listed_uuids);
    let skins = game.rreturn_sync_player_heads(&uuids);
    set_player_head_skins(skins);
}

pub fn open_global_settings_modal() {
    clear_suppress_screen_char();
    load_global_settings();
    UI_STATE.with(|cell| {
        let mut ui = cell.borrow_mut();
        ui.mode = SettingsUiMode::Global;
        ui.global_modal_open = true;
        if matches!(ui.active_tab, UiTab::Players | UiTab::Slots) {
            ui.active_tab = UiTab::Rollback;
        }
        ui.search_query.clear();
        ui.search_focused = false;
        ui.slot_input_focused = false;
        ui.slot_confirm_action = None;
        ui.renaming_branch = None;
        ui.renaming_commit = None;
        ui.slot_feedback = None;
        ui.pending_slot_op = None;
        ui.scroll_y = 0.0;
        ui.target_scroll_y = 0.0;
        ui.dragging_slider = None;
        ui.dragging_scroll = None;
        ui.pending_jump_section = None;
        ui.pending_open = false;
        ui.pending_close = false;
        ui.pending_save = false;
        ui.pending_scrub_sync = None;
        ui.pending_scrub_disk_sync = None;
    });
}

pub fn close_global_settings_modal() {
    UI_STATE.with(|cell| {
        let mut ui = cell.borrow_mut();
        ui.global_modal_open = false;
        ui.mode = SettingsUiMode::World;
        ui.search_query.clear();
        ui.search_focused = false;
        ui.slot_input_focused = false;
        ui.slot_confirm_action = None;
        ui.renaming_branch = None;
        ui.renaming_commit = None;
        ui.pending_slot_op = None;
        ui.dragging_slider = None;
        ui.dragging_scroll = None;
        ui.pending_jump_section = None;
        ui.pending_open = false;
        ui.pending_close = false;
        ui.pending_save = false;
        ui.pending_scrub_sync = None;
        ui.pending_scrub_disk_sync = None;
    });
}

pub fn request_open_settings_ui(game: &mut Game<'_>) {
    request_open_settings_tab(game, None);
}

pub fn request_open_settings_tab(game: &mut Game<'_>, tab: Option<UiTab>) {
    clear_suppress_screen_char();
    if let Some(server) = &game.integrated {
        let _ = server.call(|srv| {
            let players = collect_online_players(srv);
            if !players.is_empty() {
                with_state_mut(|st| st.online_players = players);
            }
        });
    } else {
        let players = collect_online_players(game);
        if !players.is_empty() {
            with_state_mut(|st| st.online_players = players);
        }
    }
    UI_STATE.with(|cell| {
        let mut ui = cell.borrow_mut();
        ui.mode = SettingsUiMode::World;
        ui.global_modal_open = false;
        if let Some(t) = tab {
            ui.active_tab = t;
            ui.search_query.clear();
        }
        ui.scroll_y = 0.0;
        ui.target_scroll_y = 0.0;
        ui.search_focused = false;
        ui.slot_input_focused = false;
        ui.slot_confirm_action = None;
        ui.renaming_branch = None;
        ui.renaming_commit = None;
        ui.slot_feedback = None;
        ui.slots_loaded = false;
        ui.pending_slot_op = None;
        ui.dragging_slider = None;
        ui.dragging_scroll = None;
        ui.pending_jump_section = None;
        ui.pending_close = false;
        ui.pending_open = true;
    });
    refresh_slots_from_server(game);
    if game.mod_screen_open(MOD_ID) {
        UI_STATE.with(|cell| cell.borrow_mut().pending_open = false);
    }
}

pub fn settings_ui_bounds_json() -> String {
    UI_STATE.with(|cell| {
        let ui = cell.borrow();
        let mut controls = serde_json::Map::new();
        for r in &ui.hit_regions {
            let cx = (r.rect[0] + r.rect[2] * 0.5).round() as i32;
            let cy = (r.rect[1] + r.rect[3] * 0.5).round() as i32;
            controls.insert(r.tag.clone(), serde_json::json!([cx, cy]));
        }
        let tab_name = match ui.active_tab {
            UiTab::Rollback => "rollback",
            UiTab::Scrub => "scrub",
            UiTab::Slots => "slots",
            UiTab::Players => "players",
            UiTab::System => "system",
        };
        let mode_name = match ui.mode {
            SettingsUiMode::World => "world",
            SettingsUiMode::Global => "global",
        };
        let slots_json: Vec<serde_json::Value> = ui
            .slots
            .iter()
            .map(|s| {
                serde_json::json!({
                    "name": s.name,
                    "exists": s.exists,
                    "is_active": s.is_active,
                    "game_time": s.game_time,
                    "saved_at_unix": s.saved_at_unix,
                    "guests_count": s.guests_count,
                })
            })
            .collect();
        let branches_json: Vec<serde_json::Value> = ui
            .branches
            .iter()
            .map(|b| {
                serde_json::json!({
                    "name": b.name,
                    "tip_commit": b.tip_commit,
                    "commit_count": b.commit_count,
                    "is_active": b.is_active,
                    "is_autosave": b.is_autosave,
                    "last_message": b.last_message,
                    "last_kind": b.last_kind.map(rr_vcs::CommitKind::as_str),
                    "game_time": b.game_time,
                    "saved_at_unix": b.saved_at_unix,
                    "guests_count": b.guests_count,
                })
            })
            .collect();
        let commits_json: Vec<serde_json::Value> = ui
            .expanded_commits
            .iter()
            .map(|c| {
                serde_json::json!({
                    "id": c.id,
                    "short_id": c.short_id,
                    "parent": c.parent,
                    "message": c.message,
                    "kind": c.kind.as_str(),
                    "game_time": c.game_time,
                    "saved_at_unix": c.saved_at_unix,
                    "guests_count": c.guests_count,
                    "dim": c.dim,
                    "is_head": c.is_head,
                    "is_autosave": c.is_autosave,
                    "has_thumb": c.has_thumb,
                    "branches_here": c.branches_here,
                })
            })
            .collect();
        let all_commits_json: Vec<serde_json::Value> = ui
            .all_commits
            .iter()
            .map(|c| {
                serde_json::json!({
                    "id": c.id,
                    "short_id": c.short_id,
                    "parent": c.parent,
                    "message": c.message,
                    "kind": c.kind.as_str(),
                    "game_time": c.game_time,
                    "saved_at_unix": c.saved_at_unix,
                    "guests_count": c.guests_count,
                    "dim": c.dim,
                    "is_head": c.is_head,
                    "is_autosave": c.is_autosave,
                    "has_thumb": c.has_thumb,
                    "branches_here": c.branches_here,
                })
            })
            .collect();
        let branch_view = with_mode_state(ui.mode, |st| st.slots_branch_view);
        let filter_name = match ui.slot_filter {
            SlotFilter::All => "all",
            SlotFilter::Manual => "manual",
            SlotFilter::Autosave => "autosave",
        };
        let mut out = serde_json::Map::new();
        out.insert("mode".to_owned(), serde_json::Value::String(mode_name.to_owned()));
        out.insert("slots_branch_view".to_owned(), serde_json::Value::Bool(branch_view));
        out.insert("slot_filter".to_owned(), serde_json::Value::String(filter_name.to_owned()));
        out.insert("global_open".to_owned(), serde_json::Value::Bool(ui.global_modal_open));
        out.insert("window".to_owned(), serde_json::json!(ui.window_bounds));
        out.insert("active_tab".to_owned(), serde_json::Value::String(tab_name.to_owned()));
        out.insert("header_sub".to_owned(), serde_json::Value::String(ui.header_sub.clone()));
        out.insert("scroll_y".to_owned(), serde_json::json!(ui.scroll_y));
        out.insert("target_scroll_y".to_owned(), serde_json::json!(ui.target_scroll_y));
        out.insert("max_scroll_y".to_owned(), serde_json::json!(ui.max_scroll_y));
        out.insert(
            "selected_player".to_owned(),
            serde_json::json!(ui.selected_player.map(|u| format!("{:032x}", u))),
        );
        out.insert("player_scope_scrub".to_owned(), serde_json::Value::Bool(ui.player_scope_scrub));
        out.insert("player_heads".to_owned(), serde_json::json!(snapshot_player_head_skins()));
        out.insert("hotkeys".to_owned(), serde_json::json!(ui.bound_hotkeys));
        out.insert("slot_input".to_owned(), serde_json::Value::String(ui.slot_input.clone()));
        out.insert("slot_input_focused".to_owned(), serde_json::Value::Bool(ui.slot_input_focused));
        out.insert("slots_can_admin".to_owned(), serde_json::Value::Bool(ui.slots_can_admin));
        out.insert("slots_can_save".to_owned(), serde_json::Value::Bool(ui.slots_can_save));
        out.insert("slots".to_owned(), serde_json::Value::Array(slots_json));
        out.insert(
            "head_state".to_owned(),
            serde_json::Value::String(
                match &ui.head_state {
                    rr_vcs::HeadState::Branch { .. } => "branch",
                    rr_vcs::HeadState::Detached { .. } => "detached",
                    rr_vcs::HeadState::None => "none",
                }
                .to_owned(),
            ),
        );
        out.insert(
            "current_branch".to_owned(),
            ui.head_state
                .branch_name()
                .map_or(serde_json::Value::Null, |s| serde_json::Value::String(s.to_owned())),
        );
        out.insert(
            "head_commit".to_owned(),
            ui.head_commit
                .clone()
                .map_or(serde_json::Value::Null, serde_json::Value::String),
        );
        out.insert(
            "detached_commit".to_owned(),
            ui.head_state
                .detached_commit()
                .map_or(serde_json::Value::Null, |s| serde_json::Value::String(s.to_owned())),
        );
        out.insert("branches".to_owned(), serde_json::Value::Array(branches_json));
        out.insert(
            "expanded_branch".to_owned(),
            ui.expanded_branch
                .clone()
                .map_or(serde_json::Value::Null, serde_json::Value::String),
        );
        out.insert("expanded_commits".to_owned(), serde_json::Value::Array(commits_json));
        out.insert("all_commits".to_owned(), serde_json::Value::Array(all_commits_json));
        out.insert(
            "renaming_branch".to_owned(),
            ui.renaming_branch
                .clone()
                .map_or(serde_json::Value::Null, serde_json::Value::String),
        );
        out.insert(
            "renaming_commit".to_owned(),
            ui.renaming_commit
                .clone()
                .map_or(serde_json::Value::Null, serde_json::Value::String),
        );
        out.insert("controls".to_owned(), serde_json::Value::Object(controls));
        serde_json::Value::Object(out).to_string()
    })
}

pub fn reset_settings_ui_state() {
    UI_STATE.with(|cell| *cell.borrow_mut() = SettingsUiState::default());
}

pub fn flush_settings_ui_actions(game: &mut Game<'_>) {
    if is_global_modal_open() && game.screen != Screen::Options {
        close_global_settings_modal();
    }
    let (mode, open_req, close_req, save_req, scrub_sync, scrub_disk_sync) = UI_STATE.with(|cell| {
        let mut ui = cell.borrow_mut();
        if ui.mode == SettingsUiMode::Global {
            let s = ui.pending_save;
            ui.pending_save = false;
            ui.pending_scrub_sync = None;
            ui.pending_scrub_disk_sync = None;
            return (SettingsUiMode::Global, false, false, s, None, None);
        }
        let o = ui.pending_open;
        let c = ui.pending_close;
        ui.pending_close = false;
        let s = ui.pending_save;
        ui.pending_save = false;
        let sc = ui.pending_scrub_sync.take();
        let sd = ui.pending_scrub_disk_sync.take();
        (SettingsUiMode::World, o, c, s, sc, sd)
    });

    if mode == SettingsUiMode::Global {
        if save_req {
            save_global_settings();
        }
        return;
    }

    flush_slot_ui_ops(game);

    if open_req && game.mod_screen_open(MOD_ID) {
        UI_STATE.with(|cell| cell.borrow_mut().pending_open = false);
    }
    if close_req {
        game.mod_screen_close(MOD_ID);
    }
    if let Some(en) = scrub_sync {
        sync_scrub_runtime(game, en);
    }
    if let Some(disk_en) = scrub_disk_sync {
        sync_scrub_disk_runtime(game, disk_en);
    }
    if save_req {
        save_current_settings(game);
    }
}

pub fn sync_drag_at_cursor(mx: f32, my: f32) {
    let (mode, drag_val) = UI_STATE.with(|cell| {
        let mut ui = cell.borrow_mut();
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(ui.last_frame)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        ui.last_frame = now;
        ui.scroll_y += (ui.target_scroll_y - ui.scroll_y) * (dt * 20.0).min(1.0);
        if let Some((ty, th, max_s)) = ui.dragging_scroll {
            let frac = ((my - ty) / th.max(1.0)).clamp(0.0, 1.0);
            let t = (frac * max_s).clamp(0.0, max_s);
            ui.target_scroll_y = t;
            ui.scroll_y = t;
        }
        let d = ui
            .dragging_slider
            .as_ref()
            .map(|d| (d.id, slider_snap(mx, d.track_x, d.track_w, d.min, d.max, d.step)));
        (ui.mode, d)
    });
    if let Some((id, val)) = drag_val {
        let changed = with_mode_state_mut(mode, |st| {
            let prev = read_slider_setting(st, id);
            write_slider_setting(st, id, val);
            read_slider_setting(st, id) != prev
        });
        if changed {
            if mode == SettingsUiMode::Global {
                save_global_settings();
            } else {
                UI_STATE.with(|cell| cell.borrow_mut().pending_save = true);
            }
        }
    }
}


pub fn with_ui_state_cell<R>(f: impl FnOnce(&RefCell<SettingsUiState>) -> R) -> R {
    UI_STATE.with(f)
}
