use super::settings_ui_draw::*;
use super::settings_ui_icons::{draw_ui_icon_sized, UiIcon};
use super::settings_ui_tabs::push_clipped_region;
use super::slot_thumbs::ensure_slot_thumb_loaded;
use super::types::{tr, tr_args};
use horizon_client::hud::HudBatch;
use std::path::Path;

const SIMPLE_SLOT_LOCKED_BG: u32 = 0xFF1C1E27;
const SIMPLE_CARD_H: f32 = 64.0;
const SIMPLE_THUMB_W: f32 = 96.0;
const SIMPLE_THUMB_H: f32 = 54.0;

pub fn slot_dim_label(dim: &str) -> String {
    match dim {
        "minecraft:overworld" | "overworld" => tr("rreturn.ui.slots.dim.overworld"),
        "minecraft:the_nether" | "the_nether" => tr("rreturn.ui.slots.dim.nether"),
        "minecraft:the_end" | "the_end" => tr("rreturn.ui.slots.dim.end"),
        other => other
            .split(':')
            .next_back()
            .unwrap_or(other)
            .replace('_', " "),
    }
}

fn slot_dim_placeholder_colors(dim: &str) -> (u32, u32) {
    match dim {
        "minecraft:the_nether" | "the_nether" => (0xFF241418, 0xFFCC6868),
        "minecraft:the_end" | "the_end" => (0xFF1B1628, 0xFFA58CE8),
        _ => (0xFF131D24, 0xFF6BA6C7),
    }
}

fn simple_moment_age(saved_at_unix: u64) -> String {
    if saved_at_unix == 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let diff = now.saturating_sub(saved_at_unix as i64).max(0);
    if diff < 5 {
        return tr("rreturn.ui.slots.age.now");
    }
    if diff < 60 {
        return tr_args("rreturn.ui.slots.age.sec", &[&diff.to_string()]);
    }
    if diff < 3600 {
        return tr_args("rreturn.ui.slots.age.min", &[&(diff / 60).to_string()]);
    }
    if diff < 86400 {
        return tr_args("rreturn.ui.slots.age.hr", &[&(diff / 3600).to_string()]);
    }
    tr_args("rreturn.ui.slots.age.day", &[&(diff / 86400).to_string()])
}

fn simple_moment_default_title(entry: &rr_vcs::CommitLogEntry) -> String {
    if !entry.message.trim().is_empty() {
        return entry.message.trim().to_owned();
    }
    tr(match entry.kind {
        rr_vcs::CommitKind::Manual => "rreturn.ui.slots.moment.manual",
        rr_vcs::CommitKind::Hotkey => "rreturn.ui.slots.moment.hotkey",
        rr_vcs::CommitKind::Autosave => "rreturn.ui.slots.moment.autosave",
        rr_vcs::CommitKind::Boss => "rreturn.ui.slots.moment.boss",
        rr_vcs::CommitKind::Api => "rreturn.ui.slots.moment.api",
    })
}

/// Draws a 16:9 screenshot preview box (clipped to `list_bounds`) or a styled placeholder.
pub fn draw_commit_thumb_box<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    world_root: &Path,
    commit_id: &str,
    dim: &str,
    is_head: bool,
    rect: [f32; 4],
    list_bounds: [f32; 4],
) {
    let [x, y, w, h] = rect;
    let visible = y + h >= list_bounds[1] - 2.0 && y <= list_bounds[1] + list_bounds[3] + 2.0;
    if !visible || w < 8.0 || h < 8.0 {
        return;
    }
    let (bg, accent) = slot_dim_placeholder_colors(dim);
    draw_rounded_rect(canvas, draw, rect, 2.5, bg);

    let inner = [x + 1.0, y + 1.0, (w - 2.0).max(1.0), (h - 2.0).max(1.0)];
    let drew = ensure_slot_thumb_loaded(world_root, commit_id)
        .is_some_and(|tid| canvas.dynamic_thumb(draw, &tid, inner, list_bounds, 0xFFFF_FFFF));

    if !drew {
        let icon_sz = (h * 0.32).clamp(9.0, 14.0);
        let ix = x + (w - icon_sz) * 0.5;
        let iy = if h >= 36.0 {
            y + h * 0.24
        } else {
            y + (h - icon_sz) * 0.5
        };
        draw_ui_icon_sized(canvas, draw, UiIcon::WorldCube, ix, iy, icon_sz, accent);
        if h >= 36.0 {
            let lbl = fit_text(canvas, draw, &slot_dim_label(dim), (w - 8.0).max(16.0));
            let lw = canvas.text_width(draw, &lbl);
            canvas.text(
                draw,
                &lbl,
                [(x + (w - lw) * 0.5).floor(), (y + h - 14.0).floor()],
                UI_TEXT_MUTED,
                false,
            );
        }
    }

    let border_col = if is_head { UI_BLUE } else { UI_WIN_BORDER };
    draw_rounded_border(canvas, draw, rect, 2.5, border_col);
}

/// Top view-mode switcher (`Slots | Branches`) + Refresh button shared by both views.
pub fn draw_slots_mode_bar<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    branch_view: bool,
    x: f32,
    y: f32,
    w: f32,
    list_bounds: [f32; 4],
    mouse: [f32; 2],
    regions: &mut Vec<HitRegion>,
) -> f32 {
    let h = 22.0;
    let visible = y + h >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0;
    if !visible {
        return h;
    }
    let [mx, my] = mouse;
    let in_list = hit_in_rect(mx, my, list_bounds);

    let simple_lbl = tr("rreturn.ui.slots.view.simple");
    let branch_lbl = tr("rreturn.ui.slots.view.branches");
    let sw1 = (canvas.text_width(draw, &simple_lbl) + 16.0).clamp(48.0, 96.0);
    let sw2 = (canvas.text_width(draw, &branch_lbl) + 16.0).clamp(48.0, 96.0);
    let dock_w = (sw1 + sw2 + 6.0).min((w - 64.0).max(90.0));
    let half1 = ((dock_w - 6.0) * (sw1 / (sw1 + sw2))).floor().max(38.0);
    let half2 = (dock_w - 6.0 - half1).max(38.0);
    let dock_r = [x, y, dock_w, h];
    draw_rounded_rect(canvas, draw, dock_r, 7.0, UI_SEG_DOCK);
    draw_rounded_border(canvas, draw, dock_r, 7.0, UI_DIVIDER);

    let r_simple = [x + 2.0, y + 2.0, half1, h - 4.0];
    let r_branch = [x + 4.0 + half1, y + 2.0, half2, h - 4.0];
    let s_hov = in_list && hit_in_rect(mx, my, r_simple);
    let b_hov = in_list && hit_in_rect(mx, my, r_branch);

    draw_pill(
        canvas,
        draw,
        r_simple,
        &fit_text(canvas, draw, &simple_lbl, r_simple[2] - 4.0),
        if !branch_view {
            UI_BLUE_SOFT
        } else if s_hov {
            UI_ROW_HOV
        } else {
            0x0000_0000
        },
        if !branch_view {
            UI_BLUE
        } else if s_hov {
            UI_TEXT_PRI
        } else {
            UI_TEXT_SEC
        },
    );
    draw_pill(
        canvas,
        draw,
        r_branch,
        &fit_text(canvas, draw, &branch_lbl, r_branch[2] - 4.0),
        if branch_view {
            UI_BLUE_SOFT
        } else if b_hov {
            UI_ROW_HOV
        } else {
            0x0000_0000
        },
        if branch_view {
            UI_BLUE
        } else if b_hov {
            UI_TEXT_PRI
        } else {
            UI_TEXT_SEC
        },
    );
    push_clipped_region(
        regions,
        list_bounds,
        HitRegion {
            tag: "slots.mode.simple".to_owned(),
            rect: r_simple,
            action: HitAction::SetSlotsBranchView(false),
        },
    );
    push_clipped_region(
        regions,
        list_bounds,
        HitRegion {
            tag: "slots.mode.branches".to_owned(),
            rect: r_branch,
            action: HitAction::SetSlotsBranchView(true),
        },
    );

    let ref_lbl = tr("rreturn.ui.slots.refresh");
    let ref_w = (canvas.text_width(draw, &ref_lbl) + 14.0).clamp(48.0, 86.0);
    let ref_r = [x + w - ref_w, y + 2.0, ref_w, h - 4.0];
    if ref_r[0] >= x + dock_w + 6.0 {
        let ref_hov = in_list && hit_in_rect(mx, my, ref_r);
        draw_pill(
            canvas,
            draw,
            ref_r,
            &fit_text(canvas, draw, &ref_lbl, ref_w - 6.0),
            if ref_hov { UI_PILL_HOV } else { UI_PILL_BG },
            if ref_hov { UI_TEXT_PRI } else { UI_TEXT_SEC },
        );
        push_clipped_region(
            regions,
            list_bounds,
            HitRegion {
                tag: "slot.refresh".to_owned(),
                rect: ref_r,
                action: HitAction::RefreshSlots,
            },
        );
    }
    h
}

fn draw_simple_save_bar<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    ui: &SettingsUiState,
    x: f32,
    y: f32,
    w: f32,
    list_bounds: [f32; 4],
    mouse: [f32; 2],
    regions: &mut Vec<HitRegion>,
) -> f32 {
    let h = 34.0;
    let visible = y + h >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0;
    if !visible {
        return h;
    }
    let [mx, my] = mouse;
    let in_list = hit_in_rect(mx, my, list_bounds);
    let is_renaming = ui.renaming_commit.is_some();

    draw_rounded_rect(canvas, draw, [x, y, w, h], 8.0, UI_CARD_BG);
    if is_renaming {
        draw_rounded_border(canvas, draw, [x, y, w, h], 8.0, UI_AMBER_SOFT);
    }

    let mut right_edge = x + w - 8.0;
    if is_renaming {
        let cancel_lbl = tr("rreturn.ui.slots.btn.cancel");
        let cancel_w = (canvas.text_width(draw, &cancel_lbl) + 14.0).clamp(44.0, 74.0);
        let cancel_r = [right_edge - cancel_w, y + 7.0, cancel_w, 20.0];
        let c_hov = in_list && hit_in_rect(mx, my, cancel_r);
        draw_pill(
            canvas,
            draw,
            cancel_r,
            &fit_text(canvas, draw, &cancel_lbl, cancel_w - 6.0),
            if c_hov { UI_PILL_HOV } else { UI_PILL_BG },
            UI_TEXT_SEC,
        );
        push_clipped_region(
            regions,
            list_bounds,
            HitRegion {
                tag: "slot.rename_cancel".to_owned(),
                rect: cancel_r,
                action: HitAction::CancelRenameCommit,
            },
        );
        right_edge = cancel_r[0] - 4.0;

        let apply_lbl = tr("rreturn.ui.slots.btn.apply_rename");
        let apply_w = (canvas.text_width(draw, &apply_lbl) + 14.0).clamp(52.0, 86.0);
        let apply_r = [right_edge - apply_w, y + 7.0, apply_w, 20.0];
        let a_hov = in_list && hit_in_rect(mx, my, apply_r);
        draw_pill(
            canvas,
            draw,
            apply_r,
            &fit_text(canvas, draw, &apply_lbl, apply_w - 6.0),
            if a_hov { 0xFF5499FF } else { UI_BLUE },
            UI_TEXT_PRI,
        );
        push_clipped_region(
            regions,
            list_bounds,
            HitRegion {
                tag: "slot.rename_apply".to_owned(),
                rect: apply_r,
                action: HitAction::ApplyRenameCommitFromInput,
            },
        );
        right_edge = apply_r[0] - 6.0;
    } else {
        let save_lbl = tr("rreturn.ui.slots.btn.save_moment");
        let save_w = (canvas.text_width(draw, &save_lbl) + 16.0).clamp(62.0, 126.0);
        let save_r = [right_edge - save_w, y + 7.0, save_w, 20.0];
        let s_hov = in_list && hit_in_rect(mx, my, save_r);
        let can_save = ui.slots_can_save;
        draw_pill(
            canvas,
            draw,
            save_r,
            &fit_text(canvas, draw, &save_lbl, save_w - 6.0),
            if !can_save {
                SIMPLE_SLOT_LOCKED_BG
            } else if s_hov {
                0xFF5499FF
            } else {
                UI_BLUE
            },
            if can_save { UI_TEXT_PRI } else { UI_TEXT_MUTED },
        );
        push_clipped_region(
            regions,
            list_bounds,
            HitRegion {
                tag: "slot.save_moment".to_owned(),
                rect: save_r,
                action: HitAction::CommitFromInput,
            },
        );
        right_edge = save_r[0] - 6.0;
    }

    let input_w = (right_edge - (x + 8.0)).max(50.0);
    let input_r = [x + 8.0, y + 7.0, input_w, 20.0];
    draw_rounded_rect(canvas, draw, input_r, 6.0, UI_SEARCH_BG);
    if ui.slot_input_focused {
        draw_rounded_border(canvas, draw, input_r, 6.0, UI_BLUE);
    }
    push_clipped_region(
        regions,
        list_bounds,
        HitRegion {
            tag: "slot.input".to_owned(),
            rect: input_r,
            action: HitAction::FocusSlotInput,
        },
    );

    if ui.slot_input.is_empty() {
        let ph = tr(if is_renaming {
            "rreturn.ui.slots.moment_rename_placeholder"
        } else {
            "rreturn.ui.slots.moment_placeholder"
        });
        canvas.text(
            draw,
            &fit_text(canvas, draw, &ph, input_w - 14.0),
            [input_r[0] + 7.0, input_r[1] + 6.0],
            UI_TEXT_MUTED,
            false,
        );
        if ui.slot_input_focused {
            canvas.fill(draw, [input_r[0] + 7.0, input_r[1] + 5.0, 1.0, 10.0], UI_BLUE);
        }
    } else {
        let clr_r = [input_r[0] + input_r[2] - 16.0, input_r[1] + 3.0, 14.0, 14.0];
        let shown = fit_text(canvas, draw, &ui.slot_input, input_w - 26.0);
        canvas.text(draw, &shown, [input_r[0] + 7.0, input_r[1] + 6.0], UI_TEXT_PRI, false);
        if ui.slot_input_focused {
            let cw = canvas.text_width(draw, &shown);
            canvas.fill(
                draw,
                [input_r[0] + 7.0 + cw + 1.0, input_r[1] + 5.0, 1.0, 10.0],
                UI_BLUE,
            );
        }
        let chov = in_list && hit_in_rect(mx, my, clr_r);
        draw_ui_icon_sized(
            canvas,
            draw,
            UiIcon::Close,
            clr_r[0] + 2.5,
            clr_r[1] + 2.5,
            9.0,
            if chov { UI_RED } else { UI_TEXT_SEC },
        );
        push_clipped_region(
            regions,
            list_bounds,
            HitRegion {
                tag: "slot.input_clear".to_owned(),
                rect: clr_r,
                action: HitAction::ClearSlotInput,
            },
        );
    }
    h
}

fn draw_simple_filter_bar<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    active: SlotFilter,
    total_cnt: usize,
    manual_cnt: usize,
    auto_cnt: usize,
    x: f32,
    y: f32,
    w: f32,
    list_bounds: [f32; 4],
    mouse: [f32; 2],
    regions: &mut Vec<HitRegion>,
) -> f32 {
    let h = 21.0;
    let visible = y + h >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0;
    if !visible {
        return h;
    }
    let [mx, my] = mouse;
    let in_list = hit_in_rect(mx, my, list_bounds);

    let tabs = [
        (
            SlotFilter::All,
            "slots.filter.all",
            format!("{} ({})", tr("rreturn.ui.slots.filter.all"), total_cnt),
        ),
        (
            SlotFilter::Manual,
            "slots.filter.manual",
            format!("{} ({})", tr("rreturn.ui.slots.filter.manual"), manual_cnt),
        ),
        (
            SlotFilter::Autosave,
            "slots.filter.autosave",
            format!("{} ({})", tr("rreturn.ui.slots.filter.autosave"), auto_cnt),
        ),
    ];

    let mut fx = x;
    for (filt, tag, lbl) in tabs {
        let bw = (canvas.text_width(draw, &lbl) + 14.0).clamp(42.0, (w * 0.38).max(52.0));
        if fx + bw > x + w + 1.0 {
            break;
        }
        let rect = [fx, y, bw, h];
        let is_act = active == filt;
        let hov = in_list && hit_in_rect(mx, my, rect);
        draw_pill(
            canvas,
            draw,
            rect,
            &fit_text(canvas, draw, &lbl, bw - 6.0),
            if is_act {
                UI_BLUE_SOFT
            } else if hov {
                UI_PILL_HOV
            } else {
                UI_PILL_BG
            },
            if is_act {
                UI_BLUE
            } else if hov {
                UI_TEXT_PRI
            } else {
                UI_TEXT_SEC
            },
        );
        push_clipped_region(
            regions,
            list_bounds,
            HitRegion {
                tag: tag.to_owned(),
                rect,
                action: HitAction::SetSlotFilter(filt),
            },
        );
        fx += bw + 4.0;
    }
    h
}

fn draw_simple_moment_card<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    ui: &SettingsUiState,
    entry: &rr_vcs::CommitLogEntry,
    x: f32,
    y: f32,
    w: f32,
    list_bounds: [f32; 4],
    mouse: [f32; 2],
    regions: &mut Vec<HitRegion>,
) -> f32 {
    let h = SIMPLE_CARD_H;
    let visible = y + h >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0;
    if !visible {
        return h;
    }
    let [mx, my] = mouse;
    let in_list = hit_in_rect(mx, my, list_bounds);

    draw_rounded_rect(canvas, draw, [x, y, w, h], 8.0, UI_CARD_BG);
    if entry.is_head {
        draw_rounded_border(canvas, draw, [x, y, w, h], 8.0, UI_BLUE_SOFT);
    } else if entry.is_autosave {
        draw_rounded_border(canvas, draw, [x, y, w, h], 8.0, UI_GREEN_SOFT);
    }

    let thumb_w = if w < 300.0 { 72.0 } else { SIMPLE_THUMB_W };
    let thumb_h = if w < 300.0 { 42.0 } else { SIMPLE_THUMB_H };
    let thumb_r = [x + 5.0, y + (h - thumb_h) * 0.5, thumb_w, thumb_h];
    draw_commit_thumb_box(
        canvas,
        draw,
        &ui.thumb_world_root,
        &entry.id,
        &entry.dim,
        entry.is_head,
        thumb_r,
        list_bounds,
    );

    let tx = thumb_r[0] + thumb_w + 9.0;
    let right_limit = x + w - 10.0;

    let age = simple_moment_age(entry.saved_at_unix);
    let age_w = if age.is_empty() {
        0.0
    } else {
        canvas.text_width(draw, &age) + 6.0
    };
    if !age.is_empty() {
        canvas.text(
            draw,
            &age,
            [right_limit - age_w + 6.0, y + 7.5],
            UI_TEXT_MUTED,
            false,
        );
    }

    let cur_lbl = tr("rreturn.ui.slots.current_badge");
    let auto_lbl = tr("rreturn.ui.slots.autosave_badge");
    let has_custom_title = !entry.message.trim().is_empty();
    let mut badges: Vec<(&str, u32, u32)> = Vec::new();
    if entry.is_head {
        badges.push((&cur_lbl, UI_BLUE_SOFT, UI_BLUE));
    }
    if entry.is_autosave && (has_custom_title || entry.kind != rr_vcs::CommitKind::Autosave) {
        badges.push((&auto_lbl, UI_GREEN_SOFT, UI_GREEN));
    }
    let badges_w: f32 = badges
        .iter()
        .map(|(lbl, _, _)| canvas.text_width(draw, lbl) + 13.0)
        .sum();
    let title_raw = simple_moment_default_title(entry);
    let title_max = (right_limit - age_w - tx - badges_w - 6.0).max(28.0);
    let title_fit = fit_text(canvas, draw, &title_raw, title_max);
    canvas.text(draw, &title_fit, [tx, y + 7.5], UI_TEXT_PRI, false);

    let mut bx = tx + canvas.text_width(draw, &title_fit) + 6.0;
    for (lbl, bg, fg) in badges {
        let bw = canvas.text_width(draw, lbl) + 10.0;
        if bx + bw < right_limit - age_w {
            draw_pill(canvas, draw, [bx, y + 5.5, bw, 12.0], lbl, bg, fg);
        }
        bx += bw + 3.0;
    }

    let mut meta_parts = vec![
        slot_dim_label(&entry.dim),
        tr_args("rreturn.ui.slots.meta.tick", &[&entry.game_time.to_string()]),
    ];
    if entry.guests_count > 1 {
        meta_parts.push(tr_args(
            "rreturn.ui.slots.meta.players",
            &[&entry.guests_count.to_string()],
        ));
    }
    let meta = meta_parts.join(" · ");
    canvas.text(
        draw,
        &fit_text(canvas, draw, &meta, (right_limit - tx).max(32.0)),
        [tx, y + 21.5],
        UI_TEXT_MUTED,
        false,
    );

    let can_admin = ui.slots_can_admin;
    let branch_hint = entry
        .branches_here
        .iter()
        .find(|b| b.as_str() != rr_vcs::AUTOSAVE_BRANCH)
        .cloned();
    let confirm_del = matches!(
        &ui.slot_confirm_action,
        Some(UiConfirmAction::DeleteCommit(c)) if c == &entry.id
    );

    let btns = [
        (
            format!("slot.load.{}", entry.short_id),
            tr("rreturn.ui.slots.btn.load_moment"),
            if can_admin { UI_BLUE_SOFT } else { SIMPLE_SLOT_LOCKED_BG },
            if can_admin { UI_BLUE } else { SIMPLE_SLOT_LOCKED_BG },
            if can_admin { UI_BLUE } else { UI_TEXT_MUTED },
            if can_admin { UI_TEXT_PRI } else { UI_TEXT_MUTED },
            HitAction::CheckoutCommit(branch_hint, entry.id.clone()),
        ),
        (
            format!("slot.rename.{}", entry.short_id),
            tr("rreturn.ui.slots.btn.rename"),
            UI_PILL_BG,
            UI_PILL_HOV,
            UI_TEXT_SEC,
            UI_TEXT_PRI,
            HitAction::StartRenameCommit(entry.id.clone(), entry.message.clone()),
        ),
        (
            format!("slot.delete.{}", entry.short_id),
            tr(if confirm_del {
                "rreturn.ui.slots.btn.confirm_delete"
            } else {
                "rreturn.ui.slots.btn.delete"
            }),
            if !can_admin {
                SIMPLE_SLOT_LOCKED_BG
            } else if confirm_del {
                UI_RED
            } else {
                UI_RED_SOFT
            },
            if !can_admin { SIMPLE_SLOT_LOCKED_BG } else { UI_RED },
            if !can_admin {
                UI_TEXT_MUTED
            } else if confirm_del {
                UI_TEXT_PRI
            } else {
                UI_RED
            },
            if !can_admin { UI_TEXT_MUTED } else { UI_TEXT_PRI },
            HitAction::DeleteCommit(entry.id.clone()),
        ),
    ];

    let mut px = tx;
    let btn_y = y + 38.0;
    let btn_h = 18.0;
    for (tag, lbl, bg, hov_bg, fg, hov_fg, action) in btns {
        let need_w = (canvas.text_width(draw, &lbl) + 12.0).max(34.0);
        let avail = (right_limit - px).max(0.0);
        if avail < 24.0 {
            break;
        }
        let bw = need_w.min(avail);
        let rect = [px, btn_y, bw, btn_h];
        let hov = in_list && hit_in_rect(mx, my, rect);
        draw_pill(
            canvas,
            draw,
            rect,
            &fit_text(canvas, draw, &lbl, bw - 4.0),
            if hov { hov_bg } else { bg },
            if hov { hov_fg } else { fg },
        );
        push_clipped_region(regions, list_bounds, HitRegion { tag, rect, action });
        px += bw + 4.0;
    }

    h
}

pub fn draw_simple_slots_view<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    ui: &mut SettingsUiState,
    list_bounds: [f32; 4],
    scroll_y: f32,
    mouse: [f32; 2],
    regions: &mut Vec<HitRegion>,
) -> f32 {
    let x = list_bounds[0];
    let w = list_bounds[2];
    let mut y = list_bounds[1] - scroll_y;
    let start_y = y;

    y += draw_slots_mode_bar(canvas, draw, false, x, y, w, list_bounds, mouse, regions);
    y += 6.0;
    y += draw_simple_save_bar(canvas, draw, ui, x, y, w, list_bounds, mouse, regions);
    y += 6.0;

    if let Some((ref msg, is_err)) = ui.slot_feedback {
        let bh = 22.0;
        if y + bh >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0 {
            draw_rounded_rect(
                canvas,
                draw,
                [x, y, w, bh],
                6.0,
                if is_err { UI_RED_SOFT } else { UI_GREEN_SOFT },
            );
            canvas.text(
                draw,
                &fit_text(canvas, draw, msg, (w - 16.0).max(40.0)),
                [x + 8.0, y + 7.0],
                if is_err { UI_RED } else { UI_GREEN },
                false,
            );
        }
        y += bh + 6.0;
    } else if !ui.slots_can_admin || !ui.slots_can_save {
        let perm_msg = tr(if !ui.slots_can_save {
            "rreturn.ui.slots.no_save_perm"
        } else {
            "rreturn.ui.slots.no_admin_perm"
        });
        let bh = 18.0;
        if y + bh >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0 {
            canvas.text(
                draw,
                &fit_text(canvas, draw, &perm_msg, (w - 8.0).max(40.0)),
                [x + 4.0, y + 4.0],
                UI_TEXT_MUTED,
                false,
            );
        }
        y += bh + 4.0;
    }

    let total_cnt = ui.all_commits.len();
    let auto_cnt = ui.all_commits.iter().filter(|c| c.is_autosave).count();
    let manual_cnt = total_cnt.saturating_sub(auto_cnt);
    y += draw_simple_filter_bar(
        canvas,
        draw,
        ui.slot_filter,
        total_cnt,
        manual_cnt,
        auto_cnt,
        x,
        y,
        w,
        list_bounds,
        mouse,
        regions,
    );
    y += 7.0;

    let filtered: Vec<rr_vcs::CommitLogEntry> = ui
        .all_commits
        .iter()
        .filter(|c| match ui.slot_filter {
            SlotFilter::All => true,
            SlotFilter::Manual => !c.is_autosave,
            SlotFilter::Autosave => c.is_autosave,
        })
        .cloned()
        .collect();

    if filtered.is_empty() {
        let eh = 42.0;
        if y + eh >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0 {
            draw_rounded_rect(canvas, draw, [x, y, w, eh], 8.0, UI_CARD_BG);
            let title = tr(match ui.slot_filter {
                SlotFilter::Autosave => "rreturn.ui.slots.empty_autosave",
                _ => "rreturn.ui.slots.empty_moments",
            });
            let sub = tr("rreturn.ui.slots.empty_moments_sub");
            canvas.text(
                draw,
                &fit_text(canvas, draw, &title, (w - 24.0).max(40.0)),
                [x + 12.0, y + 9.0],
                UI_TEXT_PRI,
                false,
            );
            canvas.text(
                draw,
                &fit_text(canvas, draw, &sub, (w - 24.0).max(40.0)),
                [x + 12.0, y + 23.0],
                UI_TEXT_MUTED,
                false,
            );
        }
        y += eh + 6.0;
    } else {
        for entry in &filtered {
            let ch = draw_simple_moment_card(canvas, draw, ui, entry, x, y, w, list_bounds, mouse, regions);
            y += ch + 6.0;
        }
    }

    y - start_y + 4.0
}
