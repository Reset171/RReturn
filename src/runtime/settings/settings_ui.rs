use super::super::{Game, Screen};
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
use super::settings_ui_branches::draw_slots_tab;
use super::settings_ui_tabs::{draw_grouped_tab, draw_search_tab, draw_system_tab};
use super::types::*;
use super::ui::{load_global_settings, save_current_settings, save_global_settings, sync_scrub_runtime};
use horizon_client::hud::{HudAtlas, HudBatch};
use horizon_client::mod_list::ModList;
use std::cell::RefCell;
use std::time::Instant;

use super::settings_ui_state::*;

pub fn render_settings_screen(game: &Game<'_>, draw: &mut HudBatch) {
    if !is_settings_ui_open(game) {
        return;
    }
    if consume_hide_settings_overlay_for_thumb() {
        return;
    }
    render_settings_canvas(game, draw, game.world.game_time);
}

pub fn render_global_settings_in_menu(
    draw: &mut HudBatch,
    atlas: &HudAtlas,
    cursor: (f32, f32),
    mods: &ModList,
) {
    if !is_global_modal_open() {
        return;
    }
    let canvas = MenuUiCanvas {
        atlas,
        cursor_pos: [cursor.0, cursor.1],
        mods,
    };
    render_settings_canvas(&canvas, draw, 0);
}

pub fn render_settings_canvas<C: UiCanvas>(canvas: &C, draw: &mut HudBatch, game_time: i64) {
    let [sw, sh] = canvas.screen_size(draw);
    if sw < 120.0 || sh < 80.0 {
        return;
    }
    let [mx, my] = canvas.cursor();
    sync_drag_at_cursor(mx, my);

    canvas.fill(draw, [0.0, 0.0, sw, sh * 0.5], UI_SCRIM_TOP);
    canvas.fill(draw, [0.0, sh * 0.5, sw, sh * 0.5], UI_SCRIM_BOT);

    let mx_pad = if sw < 480.0 { 6.0 } else { 20.0 };
    let my_pad = if sh < 280.0 { 5.0 } else { 12.0 };
    let win_w = (sw - mx_pad * 2.0).clamp(300.0, 760.0);
    let win_h = (sh - my_pad * 2.0).clamp(200.0, 440.0);
    let win_x = ((sw - win_w) * 0.5).floor();
    let win_y = ((sh - win_h) * 0.5).floor();

    draw_soft_shadow(canvas, draw, [win_x, win_y, win_w, win_h], 10.0, 4);
    draw_rounded_rect(canvas, draw, [win_x, win_y, win_w, win_h], 10.0, UI_WIN_BG);
    draw_rounded_border(canvas, draw, [win_x, win_y, win_w, win_h], 10.0, UI_WIN_BORDER);

    let side_w = if win_w < 460.0 { 132.0 } else { 142.0 };
    draw_rounded_left_rect(canvas, draw, [win_x + 1.0, win_y + 1.0, side_w, win_h - 2.0], 9.0, UI_SIDEBAR_BG);
    canvas.fill(draw, [win_x + side_w, win_y + 1.0, 1.0, win_h - 2.0], UI_WIN_BORDER);

    let (
        mode,
        branch_view,
        rb_counts,
        sc_counts,
        slots_cnt,
        player_cnt,
        active_tab,
        search_q,
        search_focused,
        scroll_y,
    ) = with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        if ui.mode == SettingsUiMode::Global && matches!(ui.active_tab, UiTab::Players | UiTab::Slots) {
            ui.active_tab = UiTab::Rollback;
        }
        let m = ui.mode;
        let (rb_c, sc_c, pl_c, bv) = with_mode_state(m, |st| {
            (
                count_tab_policies(st, UiTab::Rollback),
                count_tab_policies(st, UiTab::Scrub),
                st.online_players.len().max(st.player_overrides.len()),
                st.slots_branch_view,
            )
        });
        let sl_c = if bv {
            ui.branches.len().max(ui.slots.iter().filter(|s| s.exists).count())
        } else {
            ui.all_commits.len()
        };
        (
            m,
            bv,
            rb_c,
            sc_c,
            sl_c,
            pl_c,
            ui.active_tab,
            ui.search_query.clone(),
            ui.search_focused,
            ui.scroll_y,
        )
    });

    let mut regions: Vec<HitRegion> = Vec::with_capacity(112);

    draw_ui_icon(canvas, draw, UiIcon::RReturnLogo, win_x + 10.0, win_y + 9.5, UI_LOGO_BG);
    canvas.text(draw, "RReturn", [win_x + 25.0, win_y + 11.5], UI_TEXT_PRI, false);

    let search_rect = [win_x + 8.0, win_y + 28.0, side_w - 16.0, 17.0];
    let s_hov = hit_in_rect(mx, my, search_rect);
    draw_rounded_rect(canvas, draw, search_rect, 8.0, UI_SEARCH_BG);
    if search_focused || s_hov {
        draw_rounded_border(canvas, draw, search_rect, 8.0, if search_focused { UI_BLUE } else { UI_DIVIDER });
    }
    regions.push(HitRegion { tag: "search".to_owned(), rect: search_rect, action: HitAction::FocusSearch });
    let clr_rect = [search_rect[0] + search_rect[2] - 15.0, search_rect[1] + 2.0, 13.0, 13.0];
    if search_q.is_empty() {
        let ph = fit_text(canvas, draw, &tr("rreturn.ui.search_placeholder"), search_rect[2] - 14.0);
        canvas.text(draw, &ph, [search_rect[0] + 7.0, search_rect[1] + 4.5], UI_TEXT_MUTED, false);
    } else {
        let qf = fit_text(canvas, draw, &search_q, search_rect[2] - 24.0);
        canvas.text(draw, &qf, [search_rect[0] + 7.0, search_rect[1] + 4.5], UI_TEXT_PRI, false);
        if search_focused {
            let cw = canvas.text_width(draw, &qf);
            canvas.fill(draw, [search_rect[0] + 7.0 + cw + 1.0, search_rect[1] + 4.0, 1.0, 9.0], UI_BLUE);
        }
        let c_hov = hit_in_rect(mx, my, clr_rect);
        draw_ui_icon_sized(
            canvas,
            draw,
            UiIcon::Close,
            clr_rect[0] + 2.0,
            clr_rect[1] + 2.0,
            9.0,
            if c_hov { UI_RED } else { UI_TEXT_SEC },
        );
        regions.push(HitRegion { tag: "clear_search".to_owned(), rect: clr_rect, action: HitAction::ClearSearch });
    }

    let tabs: &[UiTab] = if mode == SettingsUiMode::Global {
        &UiTab::GLOBAL
    } else {
        &UiTab::ALL
    };
    let searching = !search_q.trim().is_empty();
    let compact_side = win_h < 225.0;
    let mut tab_y = win_y + 52.0;
    let tab_h = if compact_side { 20.0 } else { 22.0 };
    let tab_gap = if compact_side { 3.0 } else { 4.0 };
    for &tab in tabs.iter() {
        let tr_rect = [win_x + 8.0, tab_y, side_w - 16.0, tab_h];
        let active = !searching && active_tab == tab;
        let hov = hit_in_rect(mx, my, tr_rect);
        if active || hov {
            draw_rounded_rect(canvas, draw, tr_rect, 7.0, if active { UI_PILL_BG } else { UI_ROW_HOV });
        }
        if active {
            draw_rounded_rect(canvas, draw, [tr_rect[0] + 2.0, tr_rect[1] + 5.0, 2.0, tab_h - 10.0], 1.0, UI_BLUE);
        }
        let icon = match tab {
            UiTab::Rollback => UiIcon::Rollback,
            UiTab::Scrub => UiIcon::Scrub,
            UiTab::Slots => UiIcon::Slots,
            UiTab::Players => UiIcon::Players,
            UiTab::System => UiIcon::System,
        };
        let icon_y = tr_rect[1] + (tab_h - 12.0) * 0.5;
        draw_ui_icon(
            canvas,
            draw,
            icon,
            tr_rect[0] + 6.5,
            icon_y,
            if active { UI_BLUE } else { UI_TEXT_SEC },
        );

        let badge = match tab {
            UiTab::Rollback => format!("{}/{}", rb_counts.0, rb_counts.1),
            UiTab::Scrub => format!("{}/{}", sc_counts.0, sc_counts.1),
            UiTab::Slots => format!("{}", slots_cnt),
            UiTab::Players => format!("{}", player_cnt),
            UiTab::System => String::new(),
        };
        let tab_title_key = if tab == UiTab::Slots && !branch_view {
            "rreturn.ui.tab.slots_simple"
        } else {
            tab.title_key()
        };
        let bw = if badge.is_empty() { 0.0 } else { canvas.text_width(draw, &badge) + 7.0 };
        let lfit = fit_text(canvas, draw, &tr(tab_title_key), tr_rect[2] - 25.0 - bw);
        let ty = tr_rect[1] + (tab_h - 8.0) * 0.5;
        canvas.text(draw, &lfit, [tr_rect[0] + 21.0, ty], if active { UI_TEXT_PRI } else { UI_TEXT_SEC }, false);
        if !badge.is_empty() {
            canvas.text(
                draw,
                &badge,
                [tr_rect[0] + tr_rect[2] - bw + 1.0, ty],
                if active { UI_BLUE } else { UI_TEXT_MUTED },
                false,
            );
        }
        let tab_tag = match tab {
            UiTab::Rollback => "tab.rollback",
            UiTab::Scrub => "tab.scrub",
            UiTab::Slots => "tab.slots",
            UiTab::Players => "tab.players",
            UiTab::System => "tab.system",
        };
        regions.push(HitRegion { tag: tab_tag.to_owned(), rect: tr_rect, action: HitAction::SelectTab(tab) });
        tab_y += tab_h + tab_gap;
    }

    let right_x = win_x + side_w + 12.0;
    let right_w = (win_w - side_w - 22.0).max(80.0);
    let close_rect = [win_x + win_w - 26.0, win_y + 10.0, 16.0, 16.0];
    let c_hov = hit_in_rect(mx, my, close_rect);
    draw_rounded_rect(canvas, draw, close_rect, 8.0, if c_hov { UI_PILL_HOV } else { UI_PILL_BG });
    draw_ui_icon_sized(
        canvas,
        draw,
        UiIcon::Close,
        close_rect[0] + 3.0,
        close_rect[1] + 3.0,
        10.0,
        if c_hov { UI_TEXT_PRI } else { UI_TEXT_SEC },
    );
    regions.push(HitRegion { tag: "close".to_owned(), rect: close_rect, action: HitAction::Close });

    let hdr_title = tr(if searching {
        "rreturn.ui.search_results"
    } else if active_tab == UiTab::Slots && !branch_view {
        "rreturn.ui.tab.slots_simple"
    } else {
        active_tab.title_key()
    });
    let hdr_sub = if searching {
        search_q.trim().to_owned()
    } else if mode == SettingsUiMode::Global {
        tr("rreturn.ui.global.sub")
    } else if active_tab == UiTab::Slots && !branch_view {
        tr("rreturn.ui.tab.slots_simple.sub")
    } else {
        tr(active_tab.subtitle_key())
    };
    let hdr_text_max = (right_w - 28.0).max(30.0);
    let fit_hdr = fit_text(canvas, draw, &hdr_title, hdr_text_max);
    canvas.text(draw, &fit_hdr, [right_x, win_y + 10.0], UI_TEXT_PRI, false);
    canvas.text(draw, &fit_text(canvas, draw, &hdr_sub, hdr_text_max), [right_x, win_y + 22.0], UI_TEXT_MUTED, false);

    let mut list_top_off = 38.0;
    let mut jump_tooltip: Option<([f32; 2], String)> = None;
    if !searching && matches!(active_tab, UiTab::Rollback | UiTab::Scrub) {
        let jbar = [right_x, win_y + 35.0, (right_w - 8.0).max(60.0), 22.0];
        jump_tooltip = draw_quick_jump_bar(
            canvas,
            draw,
            active_tab,
            mode,
            jbar,
            scroll_y,
            [mx, my],
            &mut regions,
        );
        list_top_off = 61.0;
    }

    let list_x = right_x;
    let list_y = win_y + list_top_off;
    let list_w = (right_w - 8.0).max(60.0);
    let list_h = (win_h - list_top_off - 8.0).max(30.0);
    let list_bounds = [list_x, list_y, list_w, list_h];

    let clip_start = draw.vertices.len();
    let mut list_regions: Vec<HitRegion> = Vec::new();
    let total_h = with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        if searching {
            draw_search_tab(canvas, draw, &mut ui, &search_q, list_bounds, scroll_y, [mx, my], &mut list_regions)
        } else {
            ui.section_offsets.clear();
            match active_tab {
                UiTab::Rollback | UiTab::Scrub => {
                    draw_grouped_tab(canvas, draw, &mut ui, active_tab, list_bounds, scroll_y, [mx, my], &mut list_regions)
                }
                UiTab::Slots => {
                    draw_slots_tab(canvas, draw, &mut ui, list_bounds, scroll_y, [mx, my], &mut list_regions)
                }
                UiTab::Players => {
                    draw_players_tab(canvas, draw, &mut ui, game_time, list_bounds, scroll_y, [mx, my], &mut list_regions)
                }
                UiTab::System => {
                    draw_system_tab(canvas, draw, &mut ui, list_bounds, scroll_y, [mx, my], &mut list_regions)
                }
            }
        }
    });
    draw.clip_since(clip_start, list_x, list_y, list_x + list_w, list_y + list_h);

    let max_scroll = (total_h - list_h).max(0.0);
    if max_scroll > 0.5 {
        let sb_x = list_x + list_w + 3.0;
        draw_rounded_rect(canvas, draw, [sb_x, list_y, 3.0, list_h], 1.5, 0x24FFFFFF);
        let thumb_h = ((list_h / total_h) * list_h).clamp(16.0, list_h);
        let thumb_y = list_y + (scroll_y / max_scroll) * (list_h - thumb_h);
        let sb_rect = [sb_x - 2.0, list_y, 7.0, list_h];
        let sb_hov = hit_in_rect(mx, my, sb_rect);
        draw_rounded_rect(canvas, draw, [sb_x, thumb_y, 3.0, thumb_h], 1.5, if sb_hov { UI_BLUE } else { 0x99727585 });
        regions.push(HitRegion {
            tag: "scrollbar".to_owned(),
            rect: sb_rect,
            action: HitAction::ScrollTrack { track_y: list_y, track_h: list_h, max_scroll },
        });
    }

    regions.extend(list_regions);
    with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        ui.max_scroll_y = max_scroll;
        if let Some(sec_id) = ui.pending_jump_section.take()
            && let Some(&off) = ui.section_offsets.get(&sec_id)
        {
            let clamped = off.clamp(0.0, max_scroll);
            ui.target_scroll_y = clamped;
            ui.scroll_y = clamped;
        }
        ui.target_scroll_y = ui.target_scroll_y.min(max_scroll);
        ui.scroll_y = ui.scroll_y.min(max_scroll);
        ui.window_bounds = [win_x, win_y, win_w, win_h];
        ui.header_sub = hdr_sub;
        ui.hit_regions = regions;
    });

    if let Some(([tx, ty], tip)) = jump_tooltip {
        let tw = canvas.text_width(draw, &tip) + 12.0;
        let rx = tx.min(win_x + win_w - tw - 6.0).max(win_x + 6.0);
        draw_rounded_rect(canvas, draw, [rx, ty, tw, 15.0], 5.0, 0xF01C1E26);
        draw_rounded_border(canvas, draw, [rx, ty, tw, 15.0], 5.0, UI_WIN_BORDER);
        canvas.text(draw, &tip, [rx + 6.0, ty + 3.5], UI_TEXT_PRI, false);
    }
}

struct JumpBtnSpec {
    tab: UiTab,
    section: &'static str,
    icon: UiIcon,
    label_key: &'static str,
    tag: &'static str,
    scope_scrub: Option<bool>,
}

fn quick_jump_specs(tab: UiTab, mode: SettingsUiMode) -> Vec<JumpBtnSpec> {
    const RB_JUMPS: &[JumpBtnSpec] = &[
        JumpBtnSpec { tab: UiTab::Rollback, section: "rb_auto", icon: UiIcon::Clock, label_key: "rreturn.ui.jump.auto", tag: "jump.rb_auto", scope_scrub: None },
        JumpBtnSpec { tab: UiTab::Rollback, section: "rb_world", icon: UiIcon::WorldCube, label_key: "rreturn.ui.jump.world", tag: "jump.rb_world", scope_scrub: None },
        JumpBtnSpec { tab: UiTab::Rollback, section: "rb_entities", icon: UiIcon::Entities, label_key: "rreturn.ui.jump.entities", tag: "jump.rb_entities", scope_scrub: None },
        JumpBtnSpec { tab: UiTab::Rollback, section: "rb_player", icon: UiIcon::PlayerSingle, label_key: "rreturn.ui.jump.player", tag: "jump.rb_player", scope_scrub: None },
        JumpBtnSpec { tab: UiTab::Rollback, section: "rb_rules", icon: UiIcon::RulesShield, label_key: "rreturn.ui.jump.rules", tag: "jump.rb_rules", scope_scrub: None },
        JumpBtnSpec { tab: UiTab::Players, section: "players_rules", icon: UiIcon::Players, label_key: "rreturn.ui.jump.players", tag: "jump.open_players", scope_scrub: Some(false) },
    ];
    const SC_JUMPS: &[JumpBtnSpec] = &[
        JumpBtnSpec { tab: UiTab::Scrub, section: "scrub_general", icon: UiIcon::Scrub, label_key: "rreturn.ui.jump.scrub_gen", tag: "jump.scrub_general", scope_scrub: None },
        JumpBtnSpec { tab: UiTab::Scrub, section: "scrub_world", icon: UiIcon::WorldCube, label_key: "rreturn.ui.jump.world", tag: "jump.scrub_world", scope_scrub: None },
        JumpBtnSpec { tab: UiTab::Scrub, section: "scrub_entities", icon: UiIcon::Entities, label_key: "rreturn.ui.jump.entities", tag: "jump.scrub_entities", scope_scrub: None },
        JumpBtnSpec { tab: UiTab::Scrub, section: "scrub_player", icon: UiIcon::PlayerSingle, label_key: "rreturn.ui.jump.player", tag: "jump.scrub_player", scope_scrub: None },
        JumpBtnSpec { tab: UiTab::Scrub, section: "scrub_rules", icon: UiIcon::RulesShield, label_key: "rreturn.ui.jump.rules", tag: "jump.scrub_rules", scope_scrub: None },
        JumpBtnSpec { tab: UiTab::Players, section: "players_rules", icon: UiIcon::Players, label_key: "rreturn.ui.jump.players", tag: "jump.open_players", scope_scrub: Some(true) },
    ];
    let base: &[JumpBtnSpec] = match tab {
        UiTab::Rollback => RB_JUMPS,
        UiTab::Scrub => SC_JUMPS,
        _ => &[],
    };
    base.iter()
        .filter(|sp| mode == SettingsUiMode::World || sp.tab != UiTab::Players)
        .map(|sp| JumpBtnSpec {
            tab: sp.tab,
            section: sp.section,
            icon: sp.icon,
            label_key: sp.label_key,
            tag: sp.tag,
            scope_scrub: sp.scope_scrub,
        })
        .collect()
}

pub fn draw_quick_jump_bar<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    active_tab: UiTab,
    mode: SettingsUiMode,
    rect: [f32; 4],
    scroll_y: f32,
    mouse: [f32; 2],
    regions: &mut Vec<HitRegion>,
) -> Option<([f32; 2], String)> {
    let specs = quick_jump_specs(active_tab, mode);
    if specs.is_empty() {
        return None;
    }
    draw_rounded_rect(canvas, draw, rect, 6.0, UI_SEG_DOCK);
    let active_sec = with_ui_state_cell(|cell| {
        let ui = cell.borrow();
        let mut best: Option<(&str, f32)> = None;
        for sp in &specs {
            if sp.tab != active_tab {
                continue;
            }
            if let Some(&off) = ui.section_offsets.get(sp.section)
                && off <= scroll_y + 18.0
                && best.is_none_or(|(_, boff)| off >= boff)
            {
                best = Some((sp.section, off));
            }
        }
        best.map(|(s, _)| s).unwrap_or(specs[0].section)
    });

    let show_labels = rect[2] >= 400.0 || (specs.len() <= 3 && rect[2] >= 250.0);
    let [mx, my] = mouse;
    let mut cur_x = rect[0] + 3.0;
    let btn_h = rect[3] - 4.0;
    let by = rect[1] + 2.0;
    let mut tooltip: Option<([f32; 2], String)> = None;

    for (idx, sp) in specs.iter().enumerate() {
        let lbl = tr(sp.label_key);
        let is_cross = sp.tab != active_tab;
        let btn_w = if is_cross {
            let cw = if show_labels {
                20.0 + canvas.text_width(draw, &lbl) + 6.0
            } else {
                24.0
            };
            cw.min((rect[0] + rect[2] - cur_x - 3.0).max(20.0))
        } else if show_labels {
            (20.0 + canvas.text_width(draw, &lbl) + 6.0)
                .min(((rect[2] - 10.0) / specs.len() as f32).max(24.0))
        } else {
            24.0
        };
        let bx = if is_cross {
            (rect[0] + rect[2] - btn_w - 3.0).max(cur_x + 4.0)
        } else {
            cur_x
        };
        if is_cross && bx > cur_x + 2.0 {
            canvas.fill(draw, [bx - 3.0, by + 2.0, 1.0, btn_h - 4.0], UI_DIVIDER);
        }
        if bx + btn_w > rect[0] + rect[2] {
            break;
        }
        let br = [bx, by, btn_w, btn_h];
        let active = !is_cross && active_sec == sp.section;
        let hov = hit_in_rect(mx, my, br);
        let bg = if active {
            UI_BLUE
        } else if is_cross {
            if hov { UI_BLUE } else { UI_BLUE_SOFT }
        } else if hov {
            UI_PILL_HOV
        } else {
            UI_PILL_BG
        };
        draw_rounded_rect(canvas, draw, br, 4.5, bg);
        let fg = if active || (is_cross && hov) {
            UI_TEXT_PRI
        } else if is_cross {
            UI_BLUE
        } else if hov {
            UI_TEXT_PRI
        } else {
            UI_TEXT_SEC
        };
        let ix = if show_labels { br[0] + 5.0 } else { br[0] + (br[2] - 12.0) * 0.5 };
        let iy = br[1] + (br[3] - 12.0) * 0.5;
        draw_ui_icon(canvas, draw, sp.icon, ix, iy, fg);
        if show_labels {
            let lfit = fit_text(canvas, draw, &lbl, (br[2] - 21.0).max(10.0));
            canvas.text(draw, &lfit, [br[0] + 18.0, br[1] + 5.0], fg, false);
        } else if hov {
            tooltip = Some(([br[0], rect[1] + rect[3] + 3.0], lbl));
        }
        regions.push(HitRegion {
            tag: sp.tag.to_owned(),
            rect: br,
            action: HitAction::JumpToSection(sp.tab, sp.section.to_owned(), sp.scope_scrub),
        });
        if !is_cross && idx + 1 < specs.len() {
            cur_x += btn_w + 3.0;
        }
    }
    tooltip
}

