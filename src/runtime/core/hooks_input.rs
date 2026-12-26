use super::super::{
    native_lifecycle::WorldPhase,
    Game, LanHost,
};
use super::adaptive::tick_autosave_on_server;
use super::det_rng::*;
use super::disk_persist::*;
use super::restore_client::{
    apply_client_level_rollback, apply_client_rollback_with_ui,
    apply_client_rollback_with_ui_preopened,
};
use super::scrub::{cancel_scrub, ensure_scrub_pointer_free};
use super::scrub_disk_store::{scrub_disk_close_world, scrub_disk_flush_sync, scrub_disk_open_world};
use super::scrub_server::{clear_server_scrub, flush_server_scrub_to_disk, init_server_scrub_from_disk};
use super::scrub_hud::{
    activate_scrub_virtual_cursor_for_render, consume_scrub_hud_release, draw_scrub_hud,
    draw_virtual_cursor, get_scrub_real_cursor, handle_scrub_hud_mouse_pressed,
    handle_scrub_hud_mouse_released, restore_scrub_real_cursor,
};
use super::settings_ui::{
    close_global_settings_modal, flush_settings_ui_actions, handle_screen_char_typed,
    is_global_modal_open, is_settings_ui_open, request_open_settings_ui, reset_settings_ui_state,
    sync_settings_player_heads,
};
use super::settings_ui_draw::set_player_head_skins;
use super::snapshots::*;
use super::types::*;
use super::ui::{load_saved_settings, save_current_settings};
use super::ui_snapshot::*;
use std::cell::RefCell;
use std::ops::ControlFlow;

use super::hooks_hotkeys::{execute_checkpoint_rollback_hotkey, execute_checkpoint_save_hotkey};
use super::status_hud::draw_status_hud;

#[derive(Clone, Copy)]
pub enum ScreenHotkeyAction {
    SaveCheckpoint,
    LoadCheckpoint,
    ToggleScrub,
    CommitScrub,
    CancelScrub,
    StepScrub(f64),
    ToggleScrubPlay,
    ScrubJkl(i32),
    StepScrubSpeed(i32),
}

thread_local! {
    static PENDING_SCREEN_HOTKEY: RefCell<Option<(String, ScreenHotkeyAction)>> = const { RefCell::new(None) };
    static SUPPRESS_SCREEN_CHAR: RefCell<Option<std::time::Instant>> = const { RefCell::new(None) };
}

fn arm_suppress_screen_char() {
    SUPPRESS_SCREEN_CHAR.with(|c| *c.borrow_mut() = Some(std::time::Instant::now()));
}

pub fn clear_suppress_screen_char() {
    SUPPRESS_SCREEN_CHAR.with(|c| *c.borrow_mut() = None);
}

fn mod_key_binding(game: &Game<'_>, id: &str, default_key: &str) -> (String, u32) {
    game.mod_key(MOD_ID, id)
        .map(|(k, m)| (k, m.bits & 7))
        .unwrap_or_else(|| (default_key.to_owned(), 0))
}

fn is_bound_key_match(key: &str, cur_mods: u32, bound_key: &str, bound_mods: u32) -> bool {
    !bound_key.is_empty()
        && bound_key != "key.keyboard.unknown"
        && key == bound_key
        && (bound_mods == 0 || (cur_mods & bound_mods) == bound_mods)
}

fn is_scrub_key_match(key: &str, cur_mods: u32, scrub_key: &str, scrub_mods: u32) -> bool {
    if scrub_key.is_empty() || scrub_key == "key.keyboard.unknown" {
        return false;
    }
    let key_ok = key == scrub_key
        || (scrub_key.eq_ignore_ascii_case("key.keyboard.u") && key.eq_ignore_ascii_case("u"));
    key_ok && (scrub_mods == 0 || (cur_mods & scrub_mods) == scrub_mods)
}

pub fn execute_screen_hotkey_action(game: &mut Game<'_>, act: ScreenHotkeyAction) {
    match act {
        ScreenHotkeyAction::SaveCheckpoint => execute_checkpoint_save_hotkey(game),
        ScreenHotkeyAction::LoadCheckpoint => execute_checkpoint_rollback_hotkey(game),
        ScreenHotkeyAction::ToggleScrub => {
            if !with_state(|st| st.scrub_enabled) {
                mod_chat(game, &tr("command.rreturn.scrub.disabled"));
                return;
            }
            if is_scrubbing() {
                commit_scrub(game);
            } else {
                start_scrub(game);
            }
        }
        ScreenHotkeyAction::CommitScrub => commit_scrub(game),
        ScreenHotkeyAction::CancelScrub => cancel_scrub(game),
        ScreenHotkeyAction::StepScrub(delta) => step_scrub_ticks(delta),
        ScreenHotkeyAction::ToggleScrubPlay => toggle_scrub_playback(),
        ScreenHotkeyAction::ScrubJkl(dir) => scrub_jkl_action(dir),
        ScreenHotkeyAction::StepScrubSpeed(delta) => step_scrub_playback_speed(delta),
    }
}

pub fn flush_pending_screen_hotkey(game: &mut Game<'_>) {
    let pending = PENDING_SCREEN_HOTKEY.with(|c| c.borrow_mut().take().map(|(_, a)| a));
    if let Some(act) = pending {
        execute_screen_hotkey_action(game, act);
    }
}

pub fn handle_screen_key_pressed_any(
    game: &Game<'_>,
    key: &str,
    repeat: bool,
    modifiers: u32,
    canceled: &mut bool,
) -> bool {
    if is_settings_ui_open(game) && !is_scrubbing() {
        return false;
    }
    if game.title.is_some()
        || game.player.is_none()
        || game.screen == super::super::Screen::Dead
        || (!is_scrubbing() && game.rreturn_is_world_loading())
    {
        return false;
    }
    let (scrub_key, scrub_mods) = mod_key_binding(game, "scrub", "key.keyboard.u");
    let cur_mods = modifiers & 7;

    if is_scrubbing() {
        if !repeat && is_scrub_key_match(key, cur_mods, &scrub_key, scrub_mods) {
            arm_suppress_screen_char();
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::CommitScrub))
            });
            *canceled = true;
            return true;
        }
        if !repeat && (key == "key.keyboard.enter" || key == "key.keyboard.keypad_enter") {
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::CommitScrub))
            });
            *canceled = true;
            return true;
        }
        if !repeat && key == "key.keyboard.escape" {
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::CancelScrub))
            });
            *canceled = true;
            return true;
        }
        if key == "key.keyboard.left" || key == "key.keyboard.a" {
            arm_suppress_screen_char();
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::StepScrub(-1.0)))
            });
            *canceled = true;
            return true;
        }
        if key == "key.keyboard.right" || key == "key.keyboard.d" {
            arm_suppress_screen_char();
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::StepScrub(1.0)))
            });
            *canceled = true;
            return true;
        }
        if !repeat && key == "key.keyboard.space" {
            arm_suppress_screen_char();
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::ToggleScrubPlay))
            });
            *canceled = true;
            return true;
        }
        if !repeat && key == "key.keyboard.j" {
            arm_suppress_screen_char();
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::ScrubJkl(-1)))
            });
            *canceled = true;
            return true;
        }
        if !repeat && key == "key.keyboard.k" {
            arm_suppress_screen_char();
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::ScrubJkl(0)))
            });
            *canceled = true;
            return true;
        }
        if !repeat && key == "key.keyboard.l" {
            arm_suppress_screen_char();
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::ScrubJkl(1)))
            });
            *canceled = true;
            return true;
        }
        if key == "key.keyboard.left_bracket" || key == "key.keyboard.minus" {
            arm_suppress_screen_char();
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::StepScrubSpeed(-1)))
            });
            *canceled = true;
            return true;
        }
        if key == "key.keyboard.right_bracket" || key == "key.keyboard.equal" {
            arm_suppress_screen_char();
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::StepScrubSpeed(1)))
            });
            *canceled = true;
            return true;
        }
        *canceled = true;
        return true;
    }

    if repeat {
        return false;
    }
    let (save_key, save_mods) = mod_key_binding(game, "save", "key.keyboard.f7");
    let (load_key, load_mods) = mod_key_binding(game, "load", "key.keyboard.f8");

    if is_bound_key_match(key, cur_mods, &save_key, save_mods) {
        PENDING_SCREEN_HOTKEY.with(|c| {
            *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::SaveCheckpoint))
        });
        *canceled = true;
        return true;
    }
    if is_bound_key_match(key, cur_mods, &load_key, load_mods) {
        PENDING_SCREEN_HOTKEY.with(|c| {
            *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::LoadCheckpoint))
        });
        *canceled = true;
        return true;
    }
    if is_scrub_key_match(key, cur_mods, &scrub_key, scrub_mods) {
        let ctrl = (modifiers & 2) != 0;
        let focused = is_text_input_focused(game);
        if !focused || ctrl {
            if !ctrl {
                arm_suppress_screen_char();
            }
            PENDING_SCREEN_HOTKEY.with(|c| {
                *c.borrow_mut() = Some((key.to_owned(), ScreenHotkeyAction::ToggleScrub))
            });
            *canceled = true;
            return true;
        }
    }
    false
}

pub fn handle_screen_char_typed_dispatch(
    game: &Game<'_>,
    screen_id: &str,
    ch: char,
    modifiers: u32,
    canceled: &mut bool,
) {
    let suppressed = SUPPRESS_SCREEN_CHAR.with(|c| {
        c.borrow_mut()
            .take()
            .is_some_and(|at| at.elapsed() <= std::time::Duration::from_millis(60))
    });
    if suppressed || is_scrubbing() {
        *canceled = true;
        return;
    }
    if screen_id == "mod" || screen_id == "options" {
        handle_screen_char_typed(game, ch, modifiers, canceled);
    }
}

pub fn handle_play_mouse_button(game: &mut Game<'_>, button: i32, pressed: bool) -> bool {
    if !is_scrubbing() {
        if !pressed && button == 0 && consume_scrub_hud_release() {
            return true;
        }
        return false;
    }
    ensure_scrub_pointer_free(game);
    let [mx, my] = get_scrub_real_cursor(game);
    if pressed {
        let _ = handle_scrub_hud_mouse_pressed(button, mx, my);
    } else {
        handle_scrub_hud_mouse_released(button, Some(mx));
    }
    true
}

pub fn handle_screen_mouse_dragged(_game: &Game<'_>, canceled: &mut bool) {
    if is_scrubbing() && with_state(|st| st.scrub_enabled) {
        *canceled = true;
    }
}

pub fn handle_screen_render_post(
    game: &Game<'_>,
    draw: &mut horizon_client::hud::HudBatch,
    screen_id: &str,
) {
    if with_state(|st| st.scrub_enabled) && is_scrubbing() && screen_id != "dead" {
        draw_scrub_hud(game, draw);
    }
    if screen_id != "dead" {
        draw_status_hud(game, draw);
    }
}


pub fn handle_key(game: &mut Game<'_>, key: &str, action: mod_api::KeyAction) {
    let queued = PENDING_SCREEN_HOTKEY.with(|c| {
        let mut cur = c.borrow_mut();
        if matches!(action, mod_api::KeyAction::Press | mod_api::KeyAction::Repeat)
            && cur.as_ref().is_some_and(|(k, _)| k == key)
        {
            cur.take().map(|(_, a)| a)
        } else {
            None
        }
    });
    if let Some(act) = queued {
        execute_screen_hotkey_action(game, act);
        return;
    }

    if game.title.is_some()
        || game.player.is_none()
        || game.screen == super::super::Screen::Dead
        || (!is_scrubbing() && game.rreturn_is_world_loading())
    {
        return;
    }

    let (scrub_key, scrub_mods) = mod_key_binding(game, "scrub", "key.keyboard.u");
    let cur_mods = game.modifiers().bits & 7;

    if is_scrub_key_match(key, cur_mods, &scrub_key, scrub_mods) && matches!(action, mod_api::KeyAction::Release) {
        if is_scrubbing() && is_held_scrub(300) {
            commit_scrub(game);
        }
        return;
    }

    let in_playing = game.playing();
    let overlay_over_play = game.screen == super::super::Screen::Playing && !in_playing;
    if !in_playing && !overlay_over_play {
        return;
    }

    if is_scrub_key_match(key, cur_mods, &scrub_key, scrub_mods) {
        let ctrl = game.has_control_down_with_quirk();
        if !with_state(|st| st.scrub_enabled) {
            if matches!(action, mod_api::KeyAction::Press)
                && (in_playing || !is_text_input_focused(game) || ctrl)
            {
                mod_chat(game, &tr("command.rreturn.scrub.disabled"));
            }
            return;
        }
        if matches!(action, mod_api::KeyAction::Press) {
            if is_scrubbing() {
                commit_scrub(game);
            } else if in_playing || !is_text_input_focused(game) || ctrl {
                start_scrub(game);
            }
        }
        return;
    }

    if is_scrubbing() {
        if (key == "key.keyboard.enter" || key == "key.keyboard.keypad_enter")
            && matches!(action, mod_api::KeyAction::Press)
        {
            commit_scrub(game);
            return;
        }
        if key == "key.keyboard.escape" && matches!(action, mod_api::KeyAction::Press) {
            cancel_scrub(game);
            return;
        }
        if (key == "key.keyboard.left" || key == "key.keyboard.a")
            && matches!(action, mod_api::KeyAction::Press)
        {
            step_scrub_ticks(-1.0);
            return;
        }
        if (key == "key.keyboard.right" || key == "key.keyboard.d")
            && matches!(action, mod_api::KeyAction::Press)
        {
            step_scrub_ticks(1.0);
            return;
        }
        if key == "key.keyboard.space" && matches!(action, mod_api::KeyAction::Press) {
            toggle_scrub_playback();
            return;
        }
        if key == "key.keyboard.j" && matches!(action, mod_api::KeyAction::Press) {
            scrub_jkl_action(-1);
            return;
        }
        if key == "key.keyboard.k" && matches!(action, mod_api::KeyAction::Press) {
            scrub_jkl_action(0);
            return;
        }
        if key == "key.keyboard.l" && matches!(action, mod_api::KeyAction::Press) {
            scrub_jkl_action(1);
            return;
        }
        if (key == "key.keyboard.left_bracket" || key == "key.keyboard.minus")
            && matches!(action, mod_api::KeyAction::Press)
        {
            step_scrub_playback_speed(-1);
            return;
        }
        if (key == "key.keyboard.right_bracket" || key == "key.keyboard.equal")
            && matches!(action, mod_api::KeyAction::Press)
        {
            step_scrub_playback_speed(1);
            return;
        }
        return;
    }

    let pressed = matches!(action, mod_api::KeyAction::Press);
    if !pressed {
        return;
    }
    let (save_key, save_mods) = mod_key_binding(game, "save", "key.keyboard.f7");
    let (load_key, load_mods) = mod_key_binding(game, "load", "key.keyboard.f8");
    let (settings_key, settings_mods) = mod_key_binding(game, "settings_menu", "key.keyboard.m");

    if is_bound_key_match(key, cur_mods, &settings_key, settings_mods) {
        if in_playing && !is_settings_ui_open(game) {
            request_open_settings_ui(game);
        }
        return;
    }

    if is_bound_key_match(key, cur_mods, &save_key, save_mods) {
        execute_checkpoint_save_hotkey(game);
    } else if is_bound_key_match(key, cur_mods, &load_key, load_mods) {
        execute_checkpoint_rollback_hotkey(game);
    }
}


pub fn handle_mouse_scrolling(
    game: &mut Game<'_>,
    scroll: [f64; 2],
    accumulated: [i32; 2],
) -> bool {
    if !with_state(|st| st.scrub_enabled) {
        return false;
    }
    on_mouse_scroll(game, scroll, accumulated)
}

pub fn handle_frame_render_pre(
    game: &mut Game<'_>,
    world_partial: f32,
    partial: f32,
) {
    restore_scrub_real_cursor(game);
    if is_global_modal_open() && game.screen != super::super::Screen::Options {
        close_global_settings_modal();
    }
    flush_pending_screen_hotkey(game);
    flush_settings_ui_actions(game);
    poll_thumb_capture_on_frame_pre(game);
    sync_settings_player_heads(game);
    if is_settings_ui_open(game) && !thumb_will_hide_settings_overlay() {
        let _ = game.apply_screen_blur();
    }
    if !with_state(|st| st.scrub_enabled) {
        return;
    }
    on_frame_render_pre(game, world_partial, partial);
    activate_scrub_virtual_cursor_for_render(game);
}

pub fn handle_frame_render_post(game: &mut Game<'_>) {
    clear_thumb_hide_overlay_failsafe();
    restore_scrub_real_cursor(game);
    if is_scrubbing() && with_state(|st| st.scrub_enabled) {
        let _ = horizon_client::widgets::take_cursor();
        game.apply_cursor_icon();
    }
}

pub fn should_override_wheel_for_scrub(game: &Game<'_>) -> bool {
    is_scrubbing()
        && with_state(|st| st.scrub_enabled)
        && game.screen == super::super::Screen::Playing
        && game.player.is_some()
}

pub fn handle_overlay_key_during_scrub(
    game: &mut Game<'_>,
    key_name: Option<&str>,
    pressed: bool,
    released: bool,
    repeat: bool,
) -> bool {
    if !is_scrubbing() {
        return false;
    }
    if (pressed || released)
        && let Some(key) = key_name
    {
        let action = if released {
            mod_api::KeyAction::Release
        } else if repeat {
            mod_api::KeyAction::Repeat
        } else {
            mod_api::KeyAction::Press
        };
        handle_key(game, key, action);
    }
    true
}

pub fn handle_overlay_click_during_scrub(game: &mut Game<'_>) -> bool {
    if !is_scrubbing() {
        return false;
    }
    let _ = handle_play_mouse_button(game, 0, true);
    true
}

pub fn should_block_text_input_during_scrub(game: &Game<'_>) -> bool {
    with_state(|st| st.scrub_enabled) && is_scrubbing() && game.player.is_some()
}

pub fn handle_draw_overlay_hud_post(
    game: &Game<'_>,
    draw: &mut horizon_client::hud::HudBatch,
) {
    if !with_state(|st| st.scrub_enabled) || !is_scrubbing() {
        return;
    }
    if game.screen == super::super::Screen::Playing
        && (game.sign_edit.is_some() || game.book.is_some())
    {
        draw_scrub_hud(game, draw);
    }
    draw_virtual_cursor(game, draw);
}

pub fn handle_render_gui_post(
    game: &Game<'_>,
    draw: &mut horizon_client::hud::HudBatch,
) {
    if with_state(|st| st.scrub_enabled) {
        render_hud(game, draw);
    }
    if game.screen == super::super::Screen::Playing {
        draw_status_hud(game, draw);
    }
}

