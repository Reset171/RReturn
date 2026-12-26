use super::settings_ui_draw::*;
use super::settings_ui_icons::{draw_ui_icon_sized, UiIcon};
use super::settings_ui_tabs::push_clipped_region;
use super::types::{tr, tr_args};
use horizon_client::hud::HudBatch;

const BRANCH_LOCKED_BG: u32 = 0xFF1C1E27;
const BRANCH_ROW_H: f32 = 40.0;

fn branch_now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn format_branch_age(saved_at_unix: u64) -> String {
    if saved_at_unix == 0 {
        return String::new();
    }
    let diff = branch_now_unix().saturating_sub(saved_at_unix as i64).max(0);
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

fn commit_kind_label(kind: rr_vcs::CommitKind) -> String {
    tr(match kind {
        rr_vcs::CommitKind::Manual => "rreturn.ui.slots.kind.manual",
        rr_vcs::CommitKind::Hotkey => "rreturn.ui.slots.kind.hotkey",
        rr_vcs::CommitKind::Autosave => "rreturn.ui.slots.kind.autosave",
        rr_vcs::CommitKind::Boss => "rreturn.ui.slots.kind.boss",
        rr_vcs::CommitKind::Api => "rreturn.ui.slots.kind.api",
    })
}

struct BranchBtnSpec {
    tag: String,
    label: String,
    bg: u32,
    hov_bg: u32,
    fg: u32,
    hov_fg: u32,
    action: HitAction,
}

fn draw_branch_pill_row<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    specs: &[BranchBtnSpec],
    start_x: f32,
    btn_y: f32,
    btn_h: f32,
    max_right: f32,
    list_bounds: [f32; 4],
    mouse: [f32; 2],
    regions: &mut Vec<HitRegion>,
) {
    let [mx, my] = mouse;
    let in_list = hit_in_rect(mx, my, list_bounds);
    let mut bx = start_x;
    for sp in specs {
        let need_w = (canvas.text_width(draw, &sp.label) + 9.0).max(28.0);
        let avail = (max_right - bx).max(0.0);
        if avail < 20.0 {
            break;
        }
        let bw = need_w.min(avail);
        let rect = [bx, btn_y, bw, btn_h];
        let hov = in_list && hit_in_rect(mx, my, rect);
        let lbl = fit_text(canvas, draw, &sp.label, bw - 4.0);
        draw_pill(
            canvas,
            draw,
            rect,
            &lbl,
            if hov { sp.hov_bg } else { sp.bg },
            if hov { sp.hov_fg } else { sp.fg },
        );
        push_clipped_region(
            regions,
            list_bounds,
            HitRegion {
                tag: sp.tag.clone(),
                rect,
                action: sp.action.clone(),
            },
        );
        bx += bw + 3.0;
    }
}

fn draw_head_banner<C: UiCanvas>(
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
    let is_detached = matches!(ui.head_state, rr_vcs::HeadState::Detached { .. });
    let is_branch = matches!(ui.head_state, rr_vcs::HeadState::Branch { .. });
    draw_rounded_rect(canvas, draw, [x, y, w, h], 8.0, UI_CARD_BG);
    if is_detached {
        draw_rounded_border(canvas, draw, [x, y, w, h], 8.0, UI_AMBER_SOFT);
        draw_rounded_rect(canvas, draw, [x + 2.0, y + 6.0, 2.5, h - 12.0], 1.2, UI_AMBER);
    } else if is_branch {
        draw_rounded_border(canvas, draw, [x, y, w, h], 8.0, UI_BLUE_SOFT);
        draw_rounded_rect(canvas, draw, [x + 2.0, y + 6.0, 2.5, h - 12.0], 1.2, UI_BLUE);
    }

    let _ = (mouse, regions);
    let (dot_col, title, sub) = match &ui.head_state {
        rr_vcs::HeadState::Branch { branch } => {
            let cid_part = ui
                .head_commit
                .as_deref()
                .map(|c| format!(" · #{}", rr_vcs::short_commit_id(c)))
                .unwrap_or_default();
            (
                UI_BLUE,
                format!("{}{}", tr_args("rreturn.ui.slots.head_branch", &[branch]), cid_part),
                tr("rreturn.ui.slots.head_branch_sub"),
            )
        }
        rr_vcs::HeadState::Detached { commit } => (
            UI_AMBER,
            tr_args(
                "rreturn.ui.slots.detached_title",
                &[rr_vcs::short_commit_id(commit)],
            ),
            tr("rreturn.ui.slots.detached_sub"),
        ),
        rr_vcs::HeadState::None => (
            UI_TEXT_MUTED,
            tr("rreturn.ui.slots.none_title"),
            tr("rreturn.ui.slots.none_sub"),
        ),
    };
    draw_rounded_rect(canvas, draw, [x + 11.0, y + 7.5, 6.5, 6.5], 3.25, dot_col);
    let tmax = (w - 34.0).max(40.0);
    canvas.text(
        draw,
        &fit_text(canvas, draw, &title, tmax),
        [x + 22.0, y + 6.5],
        if is_detached { UI_AMBER } else { UI_TEXT_PRI },
        false,
    );
    canvas.text(
        draw,
        &fit_text(canvas, draw, &sub, (w - 24.0).max(40.0)),
        [x + 11.0, y + 19.5],
        UI_TEXT_MUTED,
        false,
    );
    h
}

fn draw_action_card<C: UiCanvas>(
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
    let raw_trimmed = ui.slot_input.trim();
    let is_renaming = ui.renaming_branch.as_deref();
    let valid_branch = rr_vcs::is_valid_branch_name(raw_trimmed);
    let has_warn = if is_renaming.is_some() {
        !raw_trimmed.is_empty() && !valid_branch
    } else {
        false
    };
    let card_h = 52.0;
    let visible = y + card_h >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0;
    if !visible {
        return card_h;
    }

    let [mx, my] = mouse;
    let in_list = hit_in_rect(mx, my, list_bounds);
    draw_rounded_rect(canvas, draw, [x, y, w, card_h], 8.0, UI_CARD_BG);
    if is_renaming.is_some() {
        draw_rounded_border(canvas, draw, [x, y, w, card_h], 8.0, UI_AMBER_SOFT);
    }

    let input_rect = [x + 10.0, y + 7.0, (w - 20.0).max(60.0), 19.0];
    draw_rounded_rect(canvas, draw, input_rect, 6.0, UI_SEARCH_BG);
    if has_warn {
        draw_rounded_border(canvas, draw, input_rect, 6.0, UI_RED);
    } else if ui.slot_input_focused {
        draw_rounded_border(canvas, draw, input_rect, 6.0, UI_BLUE);
    }
    push_clipped_region(
        regions,
        list_bounds,
        HitRegion {
            tag: "slot.input".to_owned(),
            rect: input_rect,
            action: HitAction::FocusSlotInput,
        },
    );

    if ui.slot_input.is_empty() {
        let ph = tr(if is_renaming.is_some() {
            "rreturn.ui.slots.rename_placeholder"
        } else {
            "rreturn.ui.slots.name_placeholder"
        });
        canvas.text(
            draw,
            &fit_text(canvas, draw, &ph, input_rect[2] - 16.0),
            [input_rect[0] + 8.0, input_rect[1] + 6.5],
            UI_TEXT_MUTED,
            false,
        );
        if ui.slot_input_focused {
            canvas.fill(draw, [input_rect[0] + 7.0, input_rect[1] + 4.5, 1.5, 12.0], UI_BLUE);
        }
    } else {
        let clear_r = [
            input_rect[0] + input_rect[2] - 18.0,
            input_rect[1] + 3.5,
            14.0,
            14.0,
        ];
        let txt = fit_text(canvas, draw, &ui.slot_input, input_rect[2] - 26.0);
        canvas.text(draw, &txt, [input_rect[0] + 8.0, input_rect[1] + 6.5], UI_TEXT_PRI, false);
        if ui.slot_input_focused {
            let tw = canvas.text_width(draw, &txt);
            canvas.fill(
                draw,
                [(input_rect[0] + 9.0 + tw).min(clear_r[0] - 2.0), input_rect[1] + 4.5, 1.5, 12.0],
                UI_BLUE,
            );
        }
        let chov = in_list && hit_in_rect(mx, my, clear_r);
        draw_rounded_rect(canvas, draw, clear_r, 7.0, if chov { UI_PILL_HOV } else { UI_PILL_BG });
        draw_ui_icon_sized(
            canvas,
            draw,
            UiIcon::Close,
            clear_r[0] + 3.0,
            clear_r[1] + 3.0,
            8.0,
            if chov { UI_TEXT_PRI } else { UI_TEXT_SEC },
        );
        push_clipped_region(
            regions,
            list_bounds,
            HitRegion {
                tag: "slot.input_clear".to_owned(),
                rect: clear_r,
                action: HitAction::ClearSlotInput,
            },
        );
    }

    let btn_y = y + 30.0;
    let can_save = ui.slots_can_save;
    let mut specs = Vec::new();
    if let Some(old_name) = is_renaming {
        let can_apply = valid_branch && raw_trimmed != old_name;
        specs.push(BranchBtnSpec {
            tag: "branch.rename_apply".to_owned(),
            label: tr("rreturn.ui.slots.rename_apply"),
            bg: if can_apply { UI_BLUE } else { BRANCH_LOCKED_BG },
            hov_bg: if can_apply { 0xFF569BFF } else { BRANCH_LOCKED_BG },
            fg: if can_apply { UI_TEXT_PRI } else { UI_TEXT_MUTED },
            hov_fg: if can_apply { UI_TEXT_PRI } else { UI_TEXT_MUTED },
            action: HitAction::ApplyRenameFromInput,
        });
        specs.push(BranchBtnSpec {
            tag: "branch.rename_cancel".to_owned(),
            label: tr("rreturn.ui.slots.rename_cancel"),
            bg: UI_PILL_BG,
            hov_bg: UI_PILL_HOV,
            fg: UI_TEXT_SEC,
            hov_fg: UI_TEXT_PRI,
            action: HitAction::CancelRename,
        });
    } else {
        specs.push(BranchBtnSpec {
            tag: "branch.commit".to_owned(),
            label: tr("rreturn.ui.slots.commit_btn"),
            bg: if can_save { UI_BLUE } else { BRANCH_LOCKED_BG },
            hov_bg: if can_save { 0xFF569BFF } else { BRANCH_LOCKED_BG },
            fg: if can_save { UI_TEXT_PRI } else { UI_TEXT_MUTED },
            hov_fg: if can_save { UI_TEXT_PRI } else { UI_TEXT_MUTED },
            action: HitAction::CommitFromInput,
        });
        specs.push(BranchBtnSpec {
            tag: "branch.create".to_owned(),
            label: tr("rreturn.ui.slots.create_btn"),
            bg: if can_save && valid_branch { UI_PILL_BG } else { BRANCH_LOCKED_BG },
            hov_bg: if can_save && valid_branch { UI_PILL_HOV } else { BRANCH_LOCKED_BG },
            fg: if can_save && valid_branch { UI_TEXT_PRI } else { UI_TEXT_MUTED },
            hov_fg: if can_save && valid_branch { UI_TEXT_PRI } else { UI_TEXT_MUTED },
            action: HitAction::CreateBranchFromInput,
        });
    }
    draw_branch_pill_row(canvas, draw, &specs, x + 10.0, btn_y, 17.0, x + w - 12.0, list_bounds, mouse, regions);
    if let Some(old_name) = is_renaming {
        let hint = tr_args("rreturn.ui.slots.renaming_hint", &[old_name]);
        let hw = canvas.text_width(draw, &hint).min((w - 170.0).max(0.0));
        if hw > 24.0 {
            canvas.text(
                draw,
                &fit_text(canvas, draw, &hint, hw),
                [x + w - hw - 10.0, btn_y + 5.0],
                UI_AMBER,
                false,
            );
        }
    }
    card_h
}

fn draw_commit_timeline<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    ui: &SettingsUiState,
    branch_name: Option<&str>,
    x: f32,
    y: f32,
    w: f32,
    list_bounds: [f32; 4],
    mouse: [f32; 2],
    regions: &mut Vec<HitRegion>,
) -> f32 {
    if ui.expanded_commits.is_empty() {
        let eh = 24.0;
        let visible = y + eh >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0;
        if visible {
            canvas.text(draw, &tr("rreturn.ui.slots.empty"), [x + 14.0, y + 7.0], UI_TEXT_MUTED, false);
        }
        return eh;
    }
    let total_h = ui.expanded_commits.len() as f32 * BRANCH_ROW_H;
    let rail_x = x + 15.0;
    if total_h > 14.0
        && y + total_h >= list_bounds[1] - 4.0
        && y <= list_bounds[1] + list_bounds[3] + 4.0
    {
        canvas.fill(draw, [rail_x, y + 10.0, 1.5, total_h - 24.0], UI_DIVIDER);
    }

    let can_admin = ui.slots_can_admin;
    let can_save = ui.slots_can_save;
    let mut cy = y;
    for c in &ui.expanded_commits {
        let visible = cy + BRANCH_ROW_H >= list_bounds[1] - 4.0
            && cy <= list_bounds[1] + list_bounds[3] + 4.0;
        if visible {
            canvas.fill(draw, [x + 12.0, cy, w - 24.0, 1.0], UI_DIVIDER);
            let dot_col = if c.is_head { UI_BLUE } else { UI_TEXT_SEC };
            draw_rounded_rect(canvas, draw, [rail_x - 2.5, cy + 16.5, 6.5, 6.5], 3.25, dot_col);

            let mini_w = 48.0;
            let mini_h = 27.0;
            let mini_r = [rail_x + 9.0, cy + 6.5, mini_w, mini_h];
            draw_commit_thumb_box(
                canvas,
                draw,
                &ui.thumb_world_root,
                &c.id,
                &c.dim,
                c.is_head,
                mini_r,
                list_bounds,
            );
            let content_x = mini_r[0] + mini_w + 7.0;

            let right_meta = {
                let mut parts = vec![tr_args("rreturn.ui.slots.meta.tick", &[&c.game_time.to_string()])];
                let age = format_branch_age(c.saved_at_unix);
                if !age.is_empty() {
                    parts.push(age);
                }
                parts.join(" · ")
            };
            let rm_w = canvas.text_width(draw, &right_meta);
            let rm_x = x + w - rm_w - 12.0;
            canvas.text(draw, &right_meta, [rm_x, cy + 7.5], UI_TEXT_MUTED, false);

            let label_part = if c.message.trim().is_empty() {
                format!("#{} · {}", c.short_id, commit_kind_label(c.kind))
            } else {
                format!("#{} · {}", c.short_id, c.message.trim())
            };
            let head_badge = if c.is_head {
                Some(tr("rreturn.ui.slots.active_badge"))
            } else {
                None
            };
            let hb_w = head_badge.as_ref().map_or(0.0, |b| canvas.text_width(draw, b) + 12.0);
            let lmax = (rm_x - content_x - if hb_w > 0.0 { hb_w + 6.0 } else { 4.0 }).max(24.0);
            let fit_lbl = fit_text(canvas, draw, &label_part, lmax);
            canvas.text(
                draw,
                &fit_lbl,
                [content_x, cy + 7.5],
                if c.is_head { UI_TEXT_PRI } else { UI_TEXT_SEC },
                false,
            );
            if let Some(hb) = head_badge {
                let tw = canvas.text_width(draw, &fit_lbl);
                let hbx = (content_x + tw + 6.0).min(rm_x - hb_w - 4.0);
                if hbx > content_x + 4.0 {
                    draw_pill(canvas, draw, [hbx, cy + 5.5, hb_w - 2.0, 12.0], &hb, UI_BLUE_SOFT, UI_BLUE);
                }
            }

            let mut specs = vec![BranchBtnSpec {
                tag: format!("commit.checkout.{}", c.id),
                label: tr("rreturn.ui.slots.btn.load"),
                bg: if can_admin { UI_PILL_BG } else { BRANCH_LOCKED_BG },
                hov_bg: if can_admin { UI_BLUE } else { BRANCH_LOCKED_BG },
                fg: if can_admin { UI_TEXT_PRI } else { UI_TEXT_MUTED },
                hov_fg: if can_admin { UI_TEXT_PRI } else { UI_TEXT_MUTED },
                action: HitAction::CheckoutCommit(branch_name.map(str::to_owned), c.id.clone()),
            }];
            specs.push(BranchBtnSpec {
                tag: format!("commit.fork.{}", c.id),
                label: tr("rreturn.ui.slots.btn.branch_here"),
                bg: if can_save { UI_PILL_BG } else { BRANCH_LOCKED_BG },
                hov_bg: if can_save { UI_PILL_HOV } else { BRANCH_LOCKED_BG },
                fg: if can_save { UI_TEXT_SEC } else { UI_TEXT_MUTED },
                hov_fg: if can_save { UI_TEXT_PRI } else { UI_TEXT_MUTED },
                action: HitAction::ForkBranchFromCommit(c.id.clone()),
            });
            if let Some(b) = branch_name {
                let confirm_rst = matches!(
                    &ui.slot_confirm_action,
                    Some(UiConfirmAction::ResetBranch(rb, rc)) if rb == b && rc == &c.id
                );
                specs.push(BranchBtnSpec {
                    tag: format!("commit.reset.{}", c.id),
                    label: tr(if confirm_rst {
                        "rreturn.ui.slots.btn.confirm_delete"
                    } else {
                        "rreturn.ui.slots.btn.reset"
                    }),
                    bg: if !can_admin {
                        BRANCH_LOCKED_BG
                    } else if confirm_rst {
                        UI_AMBER
                    } else {
                        UI_PILL_BG
                    },
                    hov_bg: if !can_admin { BRANCH_LOCKED_BG } else { UI_AMBER },
                    fg: if !can_admin {
                        UI_TEXT_MUTED
                    } else if confirm_rst {
                        UI_TEXT_PRI
                    } else {
                        UI_AMBER
                    },
                    hov_fg: if !can_admin { UI_TEXT_MUTED } else { UI_TEXT_PRI },
                    action: HitAction::ResetBranchToCommit(b.to_owned(), c.id.clone()),
                });
            }
            let confirm_del = matches!(
                &ui.slot_confirm_action,
                Some(UiConfirmAction::DeleteCommit(dc)) if dc == &c.id
            );
            specs.push(BranchBtnSpec {
                tag: format!("commit.delete.{}", c.id),
                label: tr(if confirm_del {
                    "rreturn.ui.slots.btn.confirm_delete"
                } else {
                    "rreturn.ui.slots.btn.delete"
                }),
                bg: if !can_admin {
                    BRANCH_LOCKED_BG
                } else if confirm_del {
                    UI_RED
                } else {
                    UI_RED_SOFT
                },
                hov_bg: if !can_admin { BRANCH_LOCKED_BG } else { UI_RED },
                fg: if !can_admin {
                    UI_TEXT_MUTED
                } else if confirm_del {
                    UI_TEXT_PRI
                } else {
                    UI_RED
                },
                hov_fg: if !can_admin { UI_TEXT_MUTED } else { UI_TEXT_PRI },
                action: HitAction::DeleteCommit(c.id.clone()),
            });
            draw_branch_pill_row(
                canvas,
                draw,
                &specs,
                content_x,
                cy + 20.5,
                15.0,
                x + w - 12.0,
                list_bounds,
                mouse,
                regions,
            );
        }
        cy += BRANCH_ROW_H;
    }
    total_h
}

fn draw_branch_card<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    ui: &SettingsUiState,
    entry: &rr_vcs::BranchInfo,
    x: f32,
    y: f32,
    w: f32,
    list_bounds: [f32; 4],
    mouse: [f32; 2],
    regions: &mut Vec<HitRegion>,
) -> f32 {
    let base_h = 56.0;
    let is_expanded = ui.expanded_branch.as_deref() == Some(entry.name.as_str());
    let history_h = if is_expanded {
        if ui.expanded_commits.is_empty() {
            24.0
        } else {
            ui.expanded_commits.len() as f32 * BRANCH_ROW_H
        }
    } else {
        0.0
    };
    let card_h = base_h + history_h;
    let visible = y + card_h >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0;
    if !visible {
        return card_h;
    }

    draw_rounded_rect(canvas, draw, [x, y, w, card_h], 8.0, UI_CARD_BG);
    if entry.is_active {
        draw_rounded_border(canvas, draw, [x, y, w, card_h], 8.0, UI_BLUE_SOFT);
        draw_rounded_rect(canvas, draw, [x + 2.0, y + 8.0, 2.5, base_h - 16.0], 1.2, UI_BLUE);
    } else if entry.is_autosave {
        draw_rounded_border(canvas, draw, [x, y, w, card_h], 8.0, UI_GREEN_SOFT);
    }

    draw_ui_icon_sized(
        canvas,
        draw,
        UiIcon::Slots,
        x + 10.0,
        y + 5.5,
        11.0,
        if entry.is_active { UI_BLUE } else if entry.is_autosave { UI_GREEN } else { UI_TEXT_SEC },
    );

    let cnt_lbl = tr_args("rreturn.ui.slots.commits_count", &[&entry.commit_count.to_string()]);
    let cnt_w = canvas.text_width(draw, &cnt_lbl);
    canvas.text(draw, &cnt_lbl, [x + w - cnt_w - 12.0, y + 6.5], UI_TEXT_MUTED, false);

    let mut badges: Vec<(&str, u32, u32)> = Vec::new();
    let head_lbl = tr("rreturn.ui.slots.active_badge");
    let auto_lbl = tr("rreturn.ui.slots.autosave_badge");
    if entry.is_active {
        badges.push((&head_lbl, UI_BLUE_SOFT, UI_BLUE));
    }
    if entry.is_autosave {
        badges.push((&auto_lbl, UI_GREEN_SOFT, UI_GREEN));
    }
    let badges_total_w: f32 = badges
        .iter()
        .map(|(lbl, _, _)| canvas.text_width(draw, lbl) + 14.0)
        .sum();
    let title_max = (x + w - cnt_w - 18.0 - (x + 25.0) - badges_total_w).max(24.0);
    let fit_title = fit_text(canvas, draw, &entry.name, title_max);
    canvas.text(draw, &fit_title, [x + 25.0, y + 6.5], UI_TEXT_PRI, false);
    let mut bx = x + 25.0 + canvas.text_width(draw, &fit_title) + 6.0;
    for (lbl, bg, fg) in badges {
        let bw = canvas.text_width(draw, lbl) + 10.0;
        if bx + bw < x + w - cnt_w - 14.0 {
            draw_pill(canvas, draw, [bx, y + 4.5, bw, 12.0], lbl, bg, fg);
        }
        bx += bw + 3.0;
    }

    let meta = if let Some(ref tip) = entry.tip_commit {
        let mut parts = vec![format!("#{}", rr_vcs::short_commit_id(tip))];
        if !entry.last_message.trim().is_empty() {
            parts.push(entry.last_message.trim().to_owned());
        } else if let Some(k) = entry.last_kind {
            parts.push(commit_kind_label(k));
        }
        parts.push(tr_args("rreturn.ui.slots.meta.tick", &[&entry.game_time.to_string()]));
        let age = format_branch_age(entry.saved_at_unix);
        if !age.is_empty() {
            parts.push(age);
        }
        parts.join(" · ")
    } else {
        tr("rreturn.ui.slots.empty")
    };
    canvas.text(
        draw,
        &fit_text(canvas, draw, &meta, (w - 22.0).max(40.0)),
        [x + 11.0, y + 20.0],
        UI_TEXT_MUTED,
        false,
    );

    let can_admin = ui.slots_can_admin;
    let can_save = ui.slots_can_save;
    let mut specs = Vec::new();
    if !entry.is_active {
        specs.push(BranchBtnSpec {
            tag: format!("branch.switch.{}", entry.name),
            label: tr("rreturn.ui.slots.btn.switch"),
            bg: if can_admin || entry.tip_commit.is_none() { UI_PILL_BG } else { BRANCH_LOCKED_BG },
            hov_bg: if can_admin || entry.tip_commit.is_none() { UI_BLUE } else { BRANCH_LOCKED_BG },
            fg: if can_admin || entry.tip_commit.is_none() { UI_TEXT_PRI } else { UI_TEXT_MUTED },
            hov_fg: if can_admin || entry.tip_commit.is_none() { UI_TEXT_PRI } else { UI_TEXT_MUTED },
            action: HitAction::SwitchBranch(entry.name.clone()),
        });
    }
    specs.push(BranchBtnSpec {
        tag: format!("branch.commit.{}", entry.name),
        label: tr("rreturn.ui.slots.btn.save"),
        bg: if can_save { UI_PILL_BG } else { BRANCH_LOCKED_BG },
        hov_bg: if can_save { UI_PILL_HOV } else { BRANCH_LOCKED_BG },
        fg: if can_save { UI_TEXT_PRI } else { UI_TEXT_MUTED },
        hov_fg: if can_save { UI_TEXT_PRI } else { UI_TEXT_MUTED },
        action: HitAction::CommitBranch(entry.name.clone()),
    });
    specs.push(BranchBtnSpec {
        tag: format!("branch.history.{}", entry.name),
        label: tr(if is_expanded {
            "rreturn.ui.slots.btn.hide_history"
        } else {
            "rreturn.ui.slots.btn.history"
        }),
        bg: if is_expanded { UI_BLUE_SOFT } else { UI_PILL_BG },
        hov_bg: UI_PILL_HOV,
        fg: if is_expanded { UI_BLUE } else { UI_TEXT_SEC },
        hov_fg: UI_TEXT_PRI,
        action: HitAction::ToggleBranchHistory(entry.name.clone()),
    });
    specs.push(BranchBtnSpec {
        tag: format!("branch.rename.{}", entry.name),
        label: tr("rreturn.ui.slots.btn.rename"),
        bg: UI_PILL_BG,
        hov_bg: UI_PILL_HOV,
        fg: UI_TEXT_SEC,
        hov_fg: UI_TEXT_PRI,
        action: HitAction::StartRenameBranch(entry.name.clone()),
    });
    let confirm_del = matches!(
        &ui.slot_confirm_action,
        Some(UiConfirmAction::DeleteBranch(b)) if b == &entry.name
    );
    specs.push(BranchBtnSpec {
        tag: format!("branch.delete.{}", entry.name),
        label: tr(if confirm_del {
            "rreturn.ui.slots.btn.confirm_delete"
        } else {
            "rreturn.ui.slots.btn.delete"
        }),
        bg: if !can_admin {
            BRANCH_LOCKED_BG
        } else if confirm_del {
            UI_RED
        } else {
            UI_RED_SOFT
        },
        hov_bg: if !can_admin { BRANCH_LOCKED_BG } else { UI_RED },
        fg: if !can_admin {
            UI_TEXT_MUTED
        } else if confirm_del {
            UI_TEXT_PRI
        } else {
            UI_RED
        },
        hov_fg: if !can_admin { UI_TEXT_MUTED } else { UI_TEXT_PRI },
        action: HitAction::DeleteBranch(entry.name.clone()),
    });
    draw_branch_pill_row(
        canvas,
        draw,
        &specs,
        x + 10.0,
        y + 33.0,
        17.0,
        x + w - 10.0,
        list_bounds,
        mouse,
        regions,
    );

    if is_expanded {
        let _ = draw_commit_timeline(
            canvas,
            draw,
            ui,
            Some(&entry.name),
            x,
            y + base_h,
            w,
            list_bounds,
            mouse,
            regions,
        );
    }
    card_h
}

pub fn draw_slots_tab<C: UiCanvas>(
    canvas: &C,
    draw: &mut HudBatch,
    ui: &mut SettingsUiState,
    list_bounds: [f32; 4],
    scroll_y: f32,
    mouse: [f32; 2],
    regions: &mut Vec<HitRegion>,
) -> f32 {
    if with_mode_state(ui.mode, |st| st.slots_branch_view) {
        draw_branches_view(canvas, draw, ui, list_bounds, scroll_y, mouse, regions)
    } else {
        draw_simple_slots_view(canvas, draw, ui, list_bounds, scroll_y, mouse, regions)
    }
}

fn draw_branches_view<C: UiCanvas>(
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

    y += draw_slots_mode_bar(canvas, draw, true, x, y, w, list_bounds, mouse, regions);
    y += 6.0;
    y += draw_head_banner(canvas, draw, ui, x, y, w, list_bounds, mouse, regions);
    y += 6.0;
    y += draw_action_card(canvas, draw, ui, x, y, w, list_bounds, mouse, regions);
    y += 7.0;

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
        let bh = 20.0;
        if y + bh >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0 {
            canvas.text(
                draw,
                &fit_text(canvas, draw, &perm_msg, (w - 8.0).max(40.0)),
                [x + 4.0, y + 6.0],
                UI_TEXT_MUTED,
                false,
            );
        }
        y += bh + 4.0;
    }

    if matches!(ui.head_state, rr_vcs::HeadState::Detached { .. })
        && ui.expanded_branch.is_none()
        && !ui.expanded_commits.is_empty()
    {
        let th = draw_commit_timeline(canvas, draw, ui, None, x, y, w, list_bounds, mouse, regions);
        y += th + 8.0;
    }

    let list_hdr = format!("{} ({})", tr("rreturn.ui.group.slots_list"), ui.branches.len());
    if y + 14.0 >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0 {
        canvas.text(draw, &list_hdr, [x + 2.0, y], UI_TEXT_MUTED, false);
    }
    y += 14.0;

    if ui.branches.is_empty() {
        let eh = 28.0;
        if y + eh >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0 {
            draw_rounded_rect(canvas, draw, [x, y, w, eh], 8.0, UI_CARD_BG);
            canvas.text(draw, &tr("rreturn.ui.slots.none_title"), [x + 12.0, y + 10.0], UI_TEXT_MUTED, false);
        }
        y += eh + 6.0;
    } else {
        for b in &ui.branches {
            let ch = draw_branch_card(canvas, draw, ui, b, x, y, w, list_bounds, mouse, regions);
            y += ch + 6.0;
        }
    }

    y - start_y + 4.0
}
