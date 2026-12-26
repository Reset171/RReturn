use super::super::{Game, Screen};
use super::hooks_input::handle_screen_key_pressed_any;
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
use super::settings_ui_branch_ops::{
    queue_apply_rename_from_input, queue_commit_from_input, queue_create_branch_from_input,
    queue_fork_from_commit,
};
use super::settings_ui_tabs::{draw_grouped_tab, draw_search_tab, draw_system_tab};
use super::types::*;
use super::ui::{load_global_settings, save_current_settings, save_global_settings, sync_scrub_runtime};
use horizon_client::hud::{HudAtlas, HudBatch};
use horizon_client::mod_list::ModList;
use std::cell::RefCell;
use std::time::Instant;

use super::settings_ui_state::*;
use super::settings_ui::*;

pub fn handle_settings_mouse_pressed_core(button: i32, mx: f32, my: f32) {
    if button != 0 {
        return;
    }
    let (mode, action_opt, win_rect) = with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        ui.search_focused = false;
        ui.slot_input_focused = false;
        let found = ui.hit_regions.iter().rev().find(|r| hit_in_rect(mx, my, r.rect)).map(|r| r.action.clone());
        if !matches!(
            found,
            Some(
                HitAction::DeleteBranch(_)
                    | HitAction::DeleteCommit(_)
                    | HitAction::ResetBranchToCommit(_, _)
            )
        ) {
            ui.slot_confirm_action = None;
        }
        (ui.mode, found, ui.window_bounds)
    });
    let close_now = || {
        if mode == SettingsUiMode::Global {
            close_global_settings_modal();
        } else {
            with_ui_state_cell(|cell| cell.borrow_mut().pending_close = true);
        }
    };
    if action_opt.is_none() && !hit_in_rect(mx, my, win_rect) {
        close_now();
        return;
    }
    let Some(action) = action_opt else {
        return;
    };
    let mark_dirty = |scrub_sync: Option<bool>, scrub_disk_sync: Option<bool>| {
        if mode == SettingsUiMode::Global {
            save_global_settings();
        } else {
            with_ui_state_cell(|cell| {
                let mut ui = cell.borrow_mut();
                ui.pending_save = true;
                if let Some(sc) = scrub_sync {
                    ui.pending_scrub_sync = Some(sc);
                }
                if let Some(sd) = scrub_disk_sync {
                    ui.pending_scrub_disk_sync = Some(sd);
                }
            });
        }
    };
    match action {
        HitAction::Close => close_now(),
        HitAction::FocusSearch => with_ui_state_cell(|cell| cell.borrow_mut().search_focused = true),
        HitAction::ClearSearch => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.search_query.clear();
            ui.search_focused = true;
            ui.scroll_y = 0.0;
            ui.target_scroll_y = 0.0;
        }),
        HitAction::SelectTab(tab) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            if ui.mode == SettingsUiMode::Global && matches!(tab, UiTab::Players | UiTab::Slots) {
                return;
            }
            ui.active_tab = tab;
            ui.search_query.clear();
            ui.search_focused = false;
            ui.slot_input_focused = false;
            ui.slot_confirm_action = None;
            ui.scroll_y = 0.0;
            ui.target_scroll_y = 0.0;
            ui.pending_jump_section = None;
            if tab == UiTab::Slots && ui.mode == SettingsUiMode::World {
                ui.pending_slot_op = Some(PendingSlotOp::Refresh);
            }
        }),
        HitAction::JumpToSection(tab, sec_id, scope_opt) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            if ui.mode == SettingsUiMode::Global && matches!(tab, UiTab::Players | UiTab::Slots) {
                return;
            }
            let same_tab = ui.active_tab == tab && ui.search_query.trim().is_empty();
            ui.active_tab = tab;
            ui.search_query.clear();
            ui.search_focused = false;
            if let Some(sc) = scope_opt {
                ui.player_scope_scrub = sc;
            }
            if same_tab && let Some(&off) = ui.section_offsets.get(&sec_id) {
                let clamped = off.clamp(0.0, ui.max_scroll_y);
                ui.target_scroll_y = clamped;
                ui.scroll_y = clamped;
                ui.pending_jump_section = None;
            } else {
                ui.scroll_y = 0.0;
                ui.target_scroll_y = 0.0;
                ui.pending_jump_section = Some(sec_id);
            }
        }),
        HitAction::SetSlotsBranchView(branch_view) => {
            with_mode_state_mut(mode, |st| st.slots_branch_view = branch_view);
            with_ui_state_cell(|cell| {
                let mut ui = cell.borrow_mut();
                ui.slot_confirm_action = None;
                ui.renaming_branch = None;
                ui.renaming_commit = None;
                ui.slot_input.clear();
                ui.slot_input_focused = false;
                ui.slot_feedback = None;
                ui.scroll_y = 0.0;
                ui.target_scroll_y = 0.0;
            });
            mark_dirty(None, None);
        }
        HitAction::SetSlotFilter(filt) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.slot_filter = filt;
            ui.slot_confirm_action = None;
            ui.scroll_y = 0.0;
            ui.target_scroll_y = 0.0;
        }),
        HitAction::RefreshSlots => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.slot_feedback = None;
            ui.pending_slot_op = Some(PendingSlotOp::Refresh);
        }),
        HitAction::FocusSlotInput => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.slot_input_focused = true;
            ui.search_focused = false;
        }),
        HitAction::ClearSlotInput => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.slot_input.clear();
            ui.slot_input_focused = true;
            ui.slot_feedback = None;
        }),
        HitAction::CommitFromInput => with_ui_state_cell(|cell| {
            queue_commit_from_input(&mut cell.borrow_mut());
        }),
        HitAction::CreateBranchFromInput => with_ui_state_cell(|cell| {
            queue_create_branch_from_input(&mut cell.borrow_mut());
        }),
        HitAction::ApplyRenameFromInput => with_ui_state_cell(|cell| {
            queue_apply_rename_from_input(&mut cell.borrow_mut());
        }),
        HitAction::CancelRename => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.renaming_branch = None;
            ui.slot_input.clear();
            ui.slot_input_focused = false;
            ui.slot_feedback = None;
        }),
        HitAction::StartRenameCommit(cid, cur_msg) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.slot_confirm_action = None;
            ui.renaming_branch = None;
            ui.renaming_commit = Some(cid);
            ui.slot_input = cur_msg;
            ui.slot_input_focused = true;
            ui.search_focused = false;
            ui.scroll_y = 0.0;
            ui.target_scroll_y = 0.0;
            ui.slot_feedback = None;
        }),
        HitAction::ApplyRenameCommitFromInput => with_ui_state_cell(|cell| {
            queue_apply_commit_rename_from_input(&mut cell.borrow_mut());
        }),
        HitAction::CancelRenameCommit => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.renaming_commit = None;
            ui.slot_input.clear();
            ui.slot_input_focused = false;
            ui.slot_feedback = None;
        }),
        HitAction::SwitchBranch(name) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            let empty_branch = ui
                .branches
                .iter()
                .find(|b| b.name == name)
                .is_some_and(|b| b.tip_commit.is_none());
            if !ui.slots_can_admin && !empty_branch {
                ui.slot_feedback = Some((tr("command.rreturn.no_permission"), true));
            } else {
                ui.pending_slot_op = Some(PendingSlotOp::SwitchBranch(name));
            }
        }),
        HitAction::CommitBranch(name) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            if !ui.slots_can_save {
                ui.slot_feedback = Some((tr("command.rreturn.no_permission"), true));
            } else {
                let msg = ui.slot_input.trim().to_owned();
                ui.pending_slot_op = Some(PendingSlotOp::CommitBranch(name, msg));
            }
        }),
        HitAction::ToggleBranchHistory(name) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.slot_confirm_action = None;
            if ui.expanded_branch.as_deref() == Some(name.as_str()) {
                ui.expanded_branch = None;
                ui.expanded_commits.clear();
            } else {
                ui.expanded_branch = Some(name.clone());
                ui.pending_slot_op = Some(PendingSlotOp::ExpandBranch(name));
            }
        }),
        HitAction::StartRenameBranch(name) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.slot_confirm_action = None;
            ui.renaming_branch = Some(name.clone());
            ui.slot_input = name;
            ui.slot_input_focused = true;
            ui.search_focused = false;
            ui.scroll_y = 0.0;
            ui.target_scroll_y = 0.0;
            ui.slot_feedback = None;
        }),
        HitAction::DeleteBranch(name) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            if !ui.slots_can_admin {
                ui.slot_feedback = Some((tr("command.rreturn.no_permission"), true));
            } else if matches!(&ui.slot_confirm_action, Some(UiConfirmAction::DeleteBranch(b)) if b == &name)
            {
                ui.slot_confirm_action = None;
                ui.pending_slot_op = Some(PendingSlotOp::DeleteBranch(name));
            } else {
                ui.slot_confirm_action = Some(UiConfirmAction::DeleteBranch(name));
            }
        }),
        HitAction::CheckoutCommit(branch_hint, cid) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            if !ui.slots_can_admin {
                ui.slot_feedback = Some((tr("command.rreturn.no_permission"), true));
            } else {
                ui.pending_slot_op = Some(PendingSlotOp::CheckoutCommit(branch_hint, cid));
            }
        }),
        HitAction::ForkBranchFromCommit(cid) => with_ui_state_cell(|cell| {
            queue_fork_from_commit(&mut cell.borrow_mut(), cid);
        }),
        HitAction::ResetBranchToCommit(branch, cid) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            if !ui.slots_can_admin {
                ui.slot_feedback = Some((tr("command.rreturn.no_permission"), true));
            } else if matches!(
                &ui.slot_confirm_action,
                Some(UiConfirmAction::ResetBranch(b, c)) if b == &branch && c == &cid
            ) {
                ui.slot_confirm_action = None;
                ui.pending_slot_op = Some(PendingSlotOp::ResetBranch(branch, cid));
            } else {
                ui.slot_confirm_action = Some(UiConfirmAction::ResetBranch(branch, cid));
            }
        }),
        HitAction::DeleteCommit(cid) => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            if !ui.slots_can_admin {
                ui.slot_feedback = Some((tr("command.rreturn.no_permission"), true));
            } else if matches!(&ui.slot_confirm_action, Some(UiConfirmAction::DeleteCommit(c)) if c == &cid)
            {
                ui.slot_confirm_action = None;
                ui.pending_slot_op = Some(PendingSlotOp::DeleteCommit(cid));
            } else {
                ui.slot_confirm_action = Some(UiConfirmAction::DeleteCommit(cid));
            }
        }),
        HitAction::SetAutoSaveMode(sched_mode) => {
            with_mode_state_mut(mode, |st| {
                st.auto_save = true;
                match sched_mode {
                    AutoSaveScheduleMode::Fixed => {
                        st.adaptive_mode = false;
                        st.use_random_interval = false;
                    }
                    AutoSaveScheduleMode::Random => {
                        st.adaptive_mode = false;
                        st.use_random_interval = true;
                    }
                    AutoSaveScheduleMode::Adaptive => {
                        st.adaptive_mode = true;
                    }
                }
            });
            mark_dirty(None, None);
        }
        HitAction::ToggleBool(id) => {
            let next_val = with_mode_state_mut(mode, |st| {
                let next = !read_bool_setting(st, id);
                write_bool_setting(st, id, next);
                next
            });
            mark_dirty(
                (id == "scrub_enabled").then_some(next_val),
                (id == "scrub_disk_enabled").then_some(next_val),
            );
        }
        HitAction::SliderStep(id, delta) => {
            with_mode_state_mut(mode, |st| {
                let cur = read_slider_setting(st, id);
                write_slider_setting(st, id, cur + delta);
            });
            mark_dirty(None, None);
        }
        HitAction::SliderDrag { id, track_x, track_w, min, max, step } => {
            let val = slider_snap(mx, track_x, track_w, min, max, step);
            with_mode_state_mut(mode, |st| write_slider_setting(st, id, val));
            with_ui_state_cell(|cell| {
                cell.borrow_mut().dragging_slider = Some(SliderDragState { id, track_x, track_w, min, max, step });
            });
            mark_dirty(None, None);
        }
        HitAction::SetAnchorMode(amode) => {
            with_mode_state_mut(mode, |st| st.anchor.mode = amode);
            mark_dirty(None, None);
        }
        HitAction::SelectPlayer(uuid, _) => {
            with_ui_state_cell(|cell| cell.borrow_mut().selected_player = Some(uuid));
        }
        HitAction::SetPlayerScope(scrub_scope) => {
            with_ui_state_cell(|cell| cell.borrow_mut().player_scope_scrub = scrub_scope);
        }
        HitAction::SetPlayerOverride(uuid, name, scrub_scope, field, val) => {
            with_mode_state_mut(mode, |st| {
                let entry = st
                    .player_overrides
                    .entry(uuid)
                    .or_insert_with(|| PlayerProfileOverrides {
                        name: name.clone(),
                        ..Default::default()
                    });
                if !name.is_empty() {
                    entry.name = name;
                }
                if scrub_scope {
                    let _ = entry.scrub.set(field, val);
                } else {
                    let _ = entry.rollback.set(field, val);
                }
                if entry.is_empty() {
                    st.player_overrides.remove(&uuid);
                }
            });
            mark_dirty(None, None);
        }
        HitAction::BatchPlayerOverrides(uuid, name, scrub_scope, val) => {
            with_mode_state_mut(mode, |st| {
                let entry = st
                    .player_overrides
                    .entry(uuid)
                    .or_insert_with(|| PlayerProfileOverrides {
                        name: name.clone(),
                        ..Default::default()
                    });
                if !name.is_empty() {
                    entry.name = name;
                }
                if scrub_scope {
                    entry.scrub.set_all(val);
                } else {
                    entry.rollback.set_all(val);
                }
                if entry.is_empty() {
                    st.player_overrides.remove(&uuid);
                }
            });
            mark_dirty(None, None);
        }
        HitAction::ResetPlayerOverrides(uuid, scrub_scope) => {
            with_mode_state_mut(mode, |st| {
                if let Some(entry) = st.player_overrides.get_mut(&uuid) {
                    if scrub_scope {
                        entry.scrub.set_all(OverrideValue::Global);
                    } else {
                        entry.rollback.set_all(OverrideValue::Global);
                    }
                    if entry.is_empty() {
                        st.player_overrides.remove(&uuid);
                    }
                }
            });
            mark_dirty(None, None);
        }
        HitAction::TogglePinPlayer(uuid) => {
            with_mode_state_mut(mode, |st| {
                if let Some(pos) = st.anchor.pinned.iter().position(|u| *u == uuid) {
                    st.anchor.pinned.remove(pos);
                } else {
                    st.anchor.pinned.push(uuid);
                    if st.anchor.mode == AnchorMode::Everyone || st.anchor.mode == AnchorMode::Rotating {
                        st.anchor.mode = AnchorMode::Manual;
                    }
                }
            });
            mark_dirty(None, None);
        }
        HitAction::ClearPins => {
            with_mode_state_mut(mode, |st| st.anchor.pinned.clear());
            mark_dirty(None, None);
        }
        HitAction::BatchGroup(group, val) => {
            with_mode_state_mut(mode, |st| {
                for e in SETTINGS_CATALOG {
                    if e.group == group {
                        write_bool_setting(st, e.id, val);
                    }
                }
            });
            mark_dirty(None, None);
        }
        HitAction::ResetDefaults => {
            with_mode_state_mut(mode, |st| {
                let head_state = st.head_state.clone();
                let head_commit = st.head_commit.clone();
                let has_auto = st.has_autosave;
                let last_save = st.last_save_tick;
                let players = st.online_players.clone();
                *st = RReturnState::default();
                st.sync_head(head_state, head_commit);
                st.has_autosave = has_auto;
                st.last_save_tick = last_save;
                st.online_players = players;
                if mode == SettingsUiMode::World {
                    sync_scrub_atomics_from_state(st);
                }
            });
            mark_dirty(Some(false), Some(false));
        }
        HitAction::ScrollTrack { track_y, track_h, max_scroll } => {
            let frac = ((my - track_y) / track_h.max(1.0)).clamp(0.0, 1.0);
            let target = (frac * max_scroll).clamp(0.0, max_scroll);
            with_ui_state_cell(|cell| {
                let mut ui = cell.borrow_mut();
                ui.target_scroll_y = target;
                ui.scroll_y = target;
                ui.dragging_scroll = Some((track_y, track_h, max_scroll));
            });
        }
    }
}

pub fn handle_settings_mouse_released_core(button: i32) {
    if button != 0 {
        return;
    }
    let (mode, was_drag) = with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        let had = ui.dragging_slider.take().is_some();
        if had && ui.mode == SettingsUiMode::World {
            ui.pending_save = true;
        }
        ui.dragging_scroll = None;
        (ui.mode, had)
    });
    if was_drag && mode == SettingsUiMode::Global {
        save_global_settings();
    }
}

pub fn handle_settings_mouse_scrolled_core(scroll_y: f64) {
    with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        ui.target_scroll_y = (ui.target_scroll_y - scroll_y as f32 * 26.0).clamp(0.0, ui.max_scroll_y);
    });
}

pub fn handle_settings_key_core(
    key: &str,
    modifiers: u32,
    close_key: &str,
    close_mods: u32,
    close_on_esc: bool,
) -> bool {
    if key == "key.keyboard.escape" {
        let cleared = with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.slot_confirm_action = None;
            if ui.renaming_branch.is_some() {
                ui.renaming_branch = None;
                ui.slot_input.clear();
                ui.slot_input_focused = false;
                true
            } else if ui.renaming_commit.is_some() {
                ui.renaming_commit = None;
                ui.slot_input.clear();
                ui.slot_input_focused = false;
                true
            } else if ui.slot_input_focused && !ui.slot_input.is_empty() {
                ui.slot_input.clear();
                true
            } else if ui.slot_input_focused {
                ui.slot_input_focused = false;
                true
            } else if ui.search_focused && !ui.search_query.is_empty() {
                ui.search_query.clear();
                ui.scroll_y = 0.0;
                ui.target_scroll_y = 0.0;
                true
            } else {
                ui.search_focused = false;
                false
            }
        });
        if cleared {
            return true;
        }
        if close_on_esc {
            close_global_settings_modal();
            return true;
        }
        return false;
    }

    if (modifiers & 2) != 0 && key == "key.keyboard.f" {
        with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.slot_input_focused = false;
            ui.search_focused = true;
        });
        return true;
    }
    if with_ui_state_cell(|cell| cell.borrow().slot_input_focused) {
        if key == "key.keyboard.backspace" {
            with_ui_state_cell(|cell| {
                let mut ui = cell.borrow_mut();
                ui.slot_input.pop();
                ui.slot_feedback = None;
            });
        } else if key == "key.keyboard.enter" || key == "key.keyboard.keypad_enter" {
            with_ui_state_cell(|cell| {
                let mut ui = cell.borrow_mut();
                if ui.renaming_branch.is_some() {
                    queue_apply_rename_from_input(&mut ui);
                } else if ui.renaming_commit.is_some() {
                    queue_apply_commit_rename_from_input(&mut ui);
                } else {
                    queue_commit_from_input(&mut ui);
                }
            });
        }
        return true;
    }
    if with_ui_state_cell(|cell| cell.borrow().search_focused) {
        if key == "key.keyboard.backspace" {
            with_ui_state_cell(|cell| {
                let mut ui = cell.borrow_mut();
                ui.search_query.pop();
                ui.scroll_y = 0.0;
                ui.target_scroll_y = 0.0;
            });
        } else if key == "key.keyboard.enter" || key == "key.keyboard.keypad_enter" {
            with_ui_state_cell(|cell| cell.borrow_mut().search_focused = false);
        }
        return true;
    }
    if !close_key.is_empty()
        && close_key != "key.keyboard.unknown"
        && key == close_key
        && (close_mods == 0 || ((modifiers & 7) & close_mods) == close_mods)
    {
        if close_on_esc {
            close_global_settings_modal();
        } else {
            with_ui_state_cell(|cell| cell.borrow_mut().pending_close = true);
        }
        return true;
    }
    match key {
        "key.keyboard.up" => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.target_scroll_y = (ui.target_scroll_y - 28.0).clamp(0.0, ui.max_scroll_y);
        }),
        "key.keyboard.down" => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.target_scroll_y = (ui.target_scroll_y + 28.0).clamp(0.0, ui.max_scroll_y);
        }),
        "key.keyboard.page_up" => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.target_scroll_y = (ui.target_scroll_y - 120.0).clamp(0.0, ui.max_scroll_y);
        }),
        "key.keyboard.page_down" => with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.target_scroll_y = (ui.target_scroll_y + 120.0).clamp(0.0, ui.max_scroll_y);
        }),
        "key.keyboard.slash" => with_ui_state_cell(|cell| cell.borrow_mut().search_focused = true),
        _ => {}
    }
    true
}

pub fn handle_settings_char_core(ch: char, modifiers: u32) {
    if (modifiers & 2) != 0 || ch.is_control() {
        return;
    }
    with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        if ui.slot_input_focused {
            let limit = if ui.renaming_branch.is_some() { 32 } else { 80 };
            if ui.slot_input.chars().count() < limit {
                ui.slot_input.push(ch);
                ui.slot_feedback = None;
            }
            return;
        }
        if !ui.search_focused {
            return;
        }
        if ui.search_query.chars().count() < 48 {
            ui.search_query.push(ch);
        }
        ui.scroll_y = 0.0;
        ui.target_scroll_y = 0.0;
    });
}

pub fn handle_screen_mouse_pressed(game: &Game<'_>, button: i32, mx: f32, my: f32, canceled: &mut bool) {
    if handle_scrub_hud_mouse_pressed(button, mx, my) {
        *canceled = true;
        return;
    }
    if is_scrubbing() {
        *canceled = true;
        return;
    }
    if !is_settings_ui_open(game) {
        return;
    }
    *canceled = true;
    handle_settings_mouse_pressed_core(button, mx, my);
}

pub fn handle_screen_mouse_released(game: &Game<'_>, button: i32, canceled: &mut bool) {
    if is_scrubbing() {
        handle_scrub_hud_mouse_released(button, Some(game.cursor()[0]));
        *canceled = true;
        return;
    }
    if consume_scrub_hud_release() {
        *canceled = true;
        return;
    }
    if !is_settings_ui_open(game) {
        return;
    }
    *canceled = true;
    handle_settings_mouse_released_core(button);
}

pub fn handle_screen_mouse_scrolled(game: &Game<'_>, scroll_y: f64, canceled: &mut bool) {
    if is_scrubbing() && with_state(|st| st.scrub_enabled) {
        if apply_scrub_wheel_delta(scroll_y) {
            *canceled = true;
        }
        return;
    }
    if !is_settings_ui_open(game) {
        return;
    }
    *canceled = true;
    handle_settings_mouse_scrolled_core(scroll_y);
}

pub fn handle_screen_key_pressed(
    game: &Game<'_>,
    key: &str,
    repeat: bool,
    modifiers: u32,
    canceled: &mut bool,
) {
    if handle_screen_key_pressed_any(game, key, repeat, modifiers, canceled) {
        return;
    }
    if !is_settings_ui_open(game) {
        return;
    }
    let (settings_key, settings_mods) = game
        .mod_key(MOD_ID, "settings_menu")
        .map(|(k, m)| (k, m.bits & 7))
        .unwrap_or_else(|| ("key.keyboard.k".to_owned(), 0));
    let is_global = game.screen == Screen::Options && is_global_modal_open();
    if handle_settings_key_core(key, modifiers, &settings_key, settings_mods, is_global) {
        *canceled = true;
    }
}

pub fn handle_screen_char_typed(game: &Game<'_>, ch: char, modifiers: u32, canceled: &mut bool) {
    if !is_settings_ui_open(game) {
        return;
    }
    *canceled = true;
    handle_settings_char_core(ch, modifiers);
}
