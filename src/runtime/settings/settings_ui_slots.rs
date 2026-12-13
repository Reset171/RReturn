use super::super::{Game, Screen};
use super::capture_timeline::create_commit_on_server_opts;
use super::commands_admin::collect_server_slot_snapshot;
use super::commands_vcs::delete_slot_on_server;
use super::disk_persist::{dispatch_pending_disk_persists, record_client_commit_cursor};
use super::disk_schema_entities::DiskUiSnapshot;
use super::policy::resolve_local_client_policy;
use super::restore::checkout_and_rollback_on_server;
use super::restore_client::apply_client_rollback_with_ui_preopened;
use super::settings_catalog::UiTab;
use super::settings_ui_draw::*;
use super::settings_ui_icons::{draw_ui_icon_sized, UiIcon};
use super::settings_ui_state::{is_world_settings_ui_open, with_ui_state_cell};
use super::settings_ui_tabs::push_clipped_region;
use super::storage::collect_slot_ui_entries;
use super::telemetry::mod_chat;
use super::types::*;
use super::ui_snapshot::{
    cache_client_ui_slot, get_cached_client_ui_slot, set_active_ui_world_root, UiScreenKind,
};
use super::ui_snapshot_menus::capture_client_ui_snapshot;
use super::ui_snapshot_restore::{close_client_container_local, preopen_client_ui_on_server};
use horizon_client::hud::HudBatch;

const SLOT_BADGE_GREEN_BG: u32 = 0x2A34C759;
const SLOT_LOCKED_BG: u32 = 0xFF1C1E27;

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn format_relative_age(saved_at_unix: u64) -> String {
    if saved_at_unix == 0 {
        return String::new();
    }
    let diff = now_unix_secs().saturating_sub(saved_at_unix as i64).max(0);
    if diff < 5 {
        return tr("rreturn.ui.slots.age.now");
    }
    if diff < 60 {
        return tr_args("rreturn.ui.slots.age.sec", &[&diff.to_string()]);
    }
    if diff < 3600 {
        return tr_args("rreturn.ui.slots.age.min", &[&(diff / 60).to_string()]);
    }
    if diff < 86_400 {
        return tr_args("rreturn.ui.slots.age.hr", &[&(diff / 3600).to_string()]);
    }
    tr_args("rreturn.ui.slots.age.day", &[&(diff / 86_400).to_string()])
}

fn format_slot_meta(entry: &SlotUiEntry) -> String {
    if !entry.exists {
        return tr("rreturn.ui.slots.empty");
    }
    let tick_part = tr_args("rreturn.ui.slots.meta.tick", &[&entry.game_time.to_string()]);
    let players_part = tr_args(
        "rreturn.ui.slots.meta.players",
        &[&entry.guests_count.to_string()],
    );
    let age_part = format_relative_age(entry.saved_at_unix);
    if age_part.is_empty() {
        format!("{tick_part} · {players_part}")
    } else {
        format!("{tick_part} · {players_part} · {age_part}")
    }
}

pub fn refresh_slots_from_server(game: &Game<'_>) {
    if let Some(server) = &game.integrated {
        if let Some((entries, can_admin, can_save)) =
            server.call(|srv| collect_server_slot_snapshot(srv))
        {
            with_ui_state_cell(|cell| {
                let mut ui = cell.borrow_mut();
                ui.slots = entries;
                ui.slots_can_admin = can_admin;
                ui.slots_can_save = can_save;
                ui.slots_loaded = true;
            });
        }
        return;
    }
    let world_root = resolve_ui_world_root(&game.world_root);
    let active = with_state(|st| st.current_slot.clone());
    let entries = if world_root.as_os_str().is_empty() {
        Vec::new()
    } else {
        collect_slot_ui_entries(&world_root, &active)
    };
    let can_admin = has_level_4_permission(game, None);
    let can_save = has_cheat_permission(game, None);
    with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        ui.slots = entries;
        ui.slots_can_admin = can_admin;
        ui.slots_can_save = can_save;
        ui.slots_loaded = true;
    });
}

fn set_slot_feedback(msg: String, is_error: bool) {
    with_ui_state_cell(|cell| {
        cell.borrow_mut().slot_feedback = Some((msg, is_error));
    });
}

pub fn queue_create_slot_from_input(ui: &mut SettingsUiState) {
    ui.slot_confirm_delete = None;
    let raw = ui.slot_input.trim().to_owned();
    if raw.is_empty() || !is_valid_slot_name(&raw) {
        ui.slot_feedback = Some((tr("rreturn.ui.slots.invalid_name"), true));
        return;
    }
    if !ui.slots_can_save {
        ui.slot_feedback = Some((tr("command.rreturn.no_permission"), true));
        return;
    }
    ui.pending_slot_op = Some(PendingSlotOp::Save(raw));
}

pub fn flush_slot_ui_ops(game: &mut Game<'_>) {
    let (open_slots_unloaded, op) = with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        let need_init = is_world_settings_ui_open(game)
            && ui.mode == SettingsUiMode::World
            && ui.active_tab == UiTab::Slots
            && !ui.slots_loaded;
        (need_init, ui.pending_slot_op.take())
    });

    let Some(op) = op else {
        if open_slots_unloaded {
            refresh_slots_from_server(game);
        }
        return;
    };

    match op {
        PendingSlotOp::Refresh => refresh_slots_from_server(game),
        PendingSlotOp::Save(slot) => {
            if !rr_vcs::is_valid_branch_name(&slot) {
                set_slot_feedback(tr("rreturn.ui.slots.invalid_name"), true);
                return;
            }
            if game.integrated.is_none() {
                set_slot_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            }
            let pre_cursor = (
                game.world.chunks.touch_cursor(),
                game.world.chunks.membership_revision(),
            );
            let dim = game.dim;
            let mut ui_snap = capture_client_ui_snapshot(game);
            if ui_snap.screen == UiScreenKind::Mod {
                ui_snap.screen = UiScreenKind::Playing;
            }
            let slot_srv = slot.clone();
            if let Some(ref server) = game.integrated {
                let ui_disk_srv = DiskUiSnapshot::from_live(&ui_snap);
                let res = server.call(move |srv| {
                    if !has_cheat_permission(srv, None) {
                        let snap = collect_server_slot_snapshot(srv);
                        return (false, None, None, None, srv.world_root.clone(), snap);
                    }
                    let saved_cid = create_commit_on_server_opts(
                        srv,
                        None,
                        Some(&slot_srv),
                        rr_vcs::CommitKind::Manual,
                        "",
                        true,
                        Some(ui_disk_srv),
                    );
                    let head_now = with_state(|st| st.head_state.clone());
                    let cid_now = with_state(|st| st.head_commit.clone());
                    let snap = collect_server_slot_snapshot(srv);
                    (true, saved_cid, Some(head_now), cid_now, srv.world_root.clone(), snap)
                });
                if let Some((perm, saved_cid_opt, head_now, cid_now, srv_root, (entries, can_admin, can_save))) = res {
                    set_active_ui_world_root(&srv_root);
                    let ok = saved_cid_opt.is_some();
                    if perm && ok {
                        if let Some(ref cid) = saved_cid_opt {
                            record_client_commit_cursor(cid, dim, pre_cursor);
                            cache_client_ui_slot(cid, std::sync::Arc::new(ui_snap));
                        }
                        if let Some(h) = head_now {
                            with_state_mut(|st| st.sync_head(h, cid_now));
                        }
                        server.post(|srv| dispatch_pending_disk_persists(srv));
                        with_ui_state_cell(|cell| {
                            let mut ui = cell.borrow_mut();
                            if ui.slot_input.trim() == slot {
                                ui.slot_input.clear();
                                ui.slot_input_focused = false;
                            }
                            ui.slots = entries;
                            ui.slots_can_admin = can_admin;
                            ui.slots_can_save = can_save;
                            ui.slots_loaded = true;
                            ui.slot_confirm_delete = None;
                            ui.slot_feedback =
                                Some((tr_args("rreturn.ui.slots.msg.saved", &[&slot]), false));
                        });
                    } else {
                        with_ui_state_cell(|cell| {
                            let mut ui = cell.borrow_mut();
                            ui.slots = entries;
                            ui.slots_can_admin = can_admin;
                            ui.slots_can_save = can_save;
                            ui.slots_loaded = true;
                            ui.slot_feedback = Some((
                                if !perm {
                                    tr("command.rreturn.no_permission")
                                } else {
                                    tr_args("command.rreturn.set.slot_failed", &[&slot])
                                },
                                true,
                            ));
                        });
                    }
                }
            }
        }
        PendingSlotOp::Select(slot) => {
            if !rr_vcs::is_valid_branch_name(&slot) {
                set_slot_feedback(tr("rreturn.ui.slots.invalid_name"), true);
                return;
            }
            if let Some(server) = &game.integrated {
                let slot_srv = slot.clone();
                if let Some((head_now, cid_now, entries, can_admin, can_save)) = server.call(move |srv| {
                    let _ = rr_vcs::attach_branch_no_checkout(&srv.world_root, &slot_srv);
                    let h = rr_vcs::read_head(&srv.world_root);
                    let c = rr_vcs::resolve_head_commit(&srv.world_root);
                    with_state_mut(|st| st.sync_head(h.clone(), c.clone()));
                    let (entries, can_admin, can_save) = collect_server_slot_snapshot(srv);
                    (h, c, entries, can_admin, can_save)
                }) {
                    with_state_mut(|st| st.sync_head(head_now, cid_now));
                    with_ui_state_cell(|cell| {
                        let mut ui = cell.borrow_mut();
                        ui.slots = entries;
                        ui.slots_can_admin = can_admin;
                        ui.slots_can_save = can_save;
                        ui.slots_loaded = true;
                        ui.slot_confirm_delete = None;
                        ui.slot_feedback =
                            Some((tr_args("rreturn.ui.slots.msg.selected", &[&slot]), false));
                    });
                }
            }
        }
        PendingSlotOp::Delete(slot) => {
            if !rr_vcs::is_valid_branch_name(&slot) {
                set_slot_feedback(tr("rreturn.ui.slots.invalid_name"), true);
                return;
            }
            let Some(server) = &game.integrated else {
                set_slot_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            };
            let slot_srv = slot.clone();
            let res = server.call(move |srv| {
                if !has_level_4_permission(srv, None) {
                    return (false, false, None, None, collect_server_slot_snapshot(srv));
                }
                let deleted = delete_slot_on_server(srv, &slot_srv);
                let h = with_state(|st| st.head_state.clone());
                let c = with_state(|st| st.head_commit.clone());
                (true, deleted, Some(h), c, collect_server_slot_snapshot(srv))
            });
            if let Some((perm, deleted, head_now, cid_now, (entries, can_admin, can_save))) = res {
                if deleted
                    && let Some(h) = head_now
                {
                    with_state_mut(|st| st.sync_head(h, cid_now));
                }
                with_ui_state_cell(|cell| {
                    let mut ui = cell.borrow_mut();
                    ui.slots = entries;
                    ui.slots_can_admin = can_admin;
                    ui.slots_can_save = can_save;
                    ui.slots_loaded = true;
                    ui.slot_confirm_delete = None;
                    ui.slot_feedback = Some((
                        if !perm {
                            tr("command.rreturn.no_permission")
                        } else if deleted {
                            tr_args("rreturn.ui.slots.msg.deleted", &[&slot])
                        } else {
                            tr_args("command.rreturn.load.slot_failed", &[&slot])
                        },
                        !(perm && deleted),
                    ));
                });
            }
        }
        PendingSlotOp::Load(slot) => {
            if !rr_vcs::is_valid_branch_name(&slot) {
                set_slot_feedback(tr("rreturn.ui.slots.invalid_name"), true);
                return;
            }
            if game.integrated.is_none() {
                set_slot_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            }
            let expected_cid = rr_vcs::resolve_commit_id(&game.world_root, &slot).ok();
            let preloaded_ui = expected_cid.as_deref().and_then(get_cached_client_ui_slot);
            let local_policy = resolve_local_client_policy(game, false);
            let slot_srv = slot.clone();
            let res = if let Some(ref server) = game.integrated {
                server.call(move |srv| {
                    if !has_level_4_permission(srv, None) {
                        return (
                            false,
                            false,
                            srv.world_root.clone(),
                            None,
                            None,
                            String::new(),
                            Some(collect_server_slot_snapshot(srv)),
                        );
                    }
                    if let Ok((new_head, cid)) =
                        checkout_and_rollback_on_server(srv, &slot_srv, None, true)
                    {
                        let matched_ui =
                            preloaded_ui.filter(|_| expected_cid.as_deref() == Some(cid.as_str()));
                        let preopened =
                            preopen_client_ui_on_server(srv, &cid, matched_ui, &local_policy);
                        (
                            true,
                            true,
                            srv.world_root.clone(),
                            Some(new_head),
                            Some(preopened),
                            cid,
                            None,
                        )
                    } else {
                        (
                            false,
                            true,
                            srv.world_root.clone(),
                            None,
                            None,
                            String::new(),
                            Some(collect_server_slot_snapshot(srv)),
                        )
                    }
                })
            } else {
                None
            };
            if let Some((ok, perm, srv_root, new_head, preopened, actual_cid, refresh_snap)) = res
            {
                set_active_ui_world_root(&srv_root);
                if ok {
                    if let Some(h) = new_head {
                        with_state_mut(|st| {
                            st.sync_head(
                                h,
                                (!actual_cid.is_empty()).then(|| actual_cid.clone()),
                            )
                        });
                    }
                    with_ui_state_cell(|cell| {
                        let mut ui = cell.borrow_mut();
                        ui.pending_open = false;
                        ui.pending_close = false;
                        ui.slot_input_focused = false;
                        ui.slot_confirm_delete = None;
                        ui.slot_feedback = None;
                        ui.slots_loaded = false;
                    });
                    game.mod_screen_close(MOD_ID);
                    close_client_container_local(game);
                    game.screen = Screen::Playing;
                    apply_client_rollback_with_ui_preopened(
                        game,
                        &actual_cid,
                        true,
                        true,
                        preopened,
                    );
                    mod_chat(
                        game,
                        &tr_args(
                            "command.rreturn.load.slot_success",
                            &[&slot, &game.world.game_time.to_string()],
                        ),
                    );
                } else if let Some((entries, can_admin, can_save)) = refresh_snap {
                    with_ui_state_cell(|cell| {
                        let mut ui = cell.borrow_mut();
                        ui.slots = entries;
                        ui.slots_can_admin = can_admin;
                        ui.slots_can_save = can_save;
                        ui.slots_loaded = true;
                        ui.slot_confirm_delete = None;
                        ui.slot_feedback = Some((
                            if !perm {
                                tr("command.rreturn.no_permission")
                            } else {
                                tr_args("command.rreturn.load.slot_failed", &[&slot])
                            },
                            true,
                        ));
                    });
                }
            }
        }
    }
}

struct SlotBtnSpec {
    tag: String,
    label: String,
    bg: u32,
    hov_bg: u32,
    fg: u32,
    hov_fg: u32,
    action: HitAction,
}

fn slot_button_specs(ui: &SettingsUiState, entry: &SlotUiEntry) -> Vec<SlotBtnSpec> {
    let mut btns = Vec::new();
    if entry.exists {
        let can = ui.slots_can_admin;
        btns.push(SlotBtnSpec {
            tag: format!("slot.load.{}", entry.name),
            label: tr("rreturn.ui.slots.btn.load"),
            bg: if can { UI_BLUE_SOFT } else { SLOT_LOCKED_BG },
            hov_bg: if can { UI_BLUE } else { SLOT_LOCKED_BG },
            fg: if can { UI_BLUE } else { UI_TEXT_MUTED },
            hov_fg: if can { UI_TEXT_PRI } else { UI_TEXT_MUTED },
            action: HitAction::LoadSlot(entry.name.clone()),
        });
    }
    let can_save = ui.slots_can_save;
    btns.push(SlotBtnSpec {
        tag: format!("slot.save.{}", entry.name),
        label: tr(if entry.exists {
            "rreturn.ui.slots.btn.save"
        } else {
            "rreturn.ui.slots.btn.create_default"
        }),
        bg: if can_save { UI_PILL_BG } else { SLOT_LOCKED_BG },
        hov_bg: if can_save { UI_PILL_HOV } else { SLOT_LOCKED_BG },
        fg: if can_save { UI_TEXT_PRI } else { UI_TEXT_MUTED },
        hov_fg: if can_save { UI_TEXT_PRI } else { UI_TEXT_MUTED },
        action: HitAction::SaveSlot(entry.name.clone()),
    });
    if !entry.is_active {
        btns.push(SlotBtnSpec {
            tag: format!("slot.select.{}", entry.name),
            label: tr("rreturn.ui.slots.btn.select"),
            bg: UI_PILL_BG,
            hov_bg: UI_PILL_HOV,
            fg: UI_TEXT_SEC,
            hov_fg: UI_TEXT_PRI,
            action: HitAction::SelectSlot(entry.name.clone()),
        });
    }
    {
        let confirm = ui.slot_confirm_delete.as_deref() == Some(entry.name.as_str());
        let can_del = ui.slots_can_admin;
        btns.push(SlotBtnSpec {
            tag: format!("slot.delete.{}", entry.name),
            label: tr(if confirm {
                "rreturn.ui.slots.btn.confirm_delete"
            } else {
                "rreturn.ui.slots.btn.delete"
            }),
            bg: if !can_del {
                SLOT_LOCKED_BG
            } else if confirm {
                UI_RED
            } else {
                UI_RED_SOFT
            },
            hov_bg: if !can_del {
                SLOT_LOCKED_BG
            } else {
                UI_RED
            },
            fg: if !can_del {
                UI_TEXT_MUTED
            } else if confirm {
                UI_TEXT_PRI
            } else {
                UI_RED
            },
            hov_fg: if !can_del { UI_TEXT_MUTED } else { UI_TEXT_PRI },
            action: HitAction::DeleteSlot(entry.name.clone()),
        });
    }
    btns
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
    let x = list_bounds[0];
    let w = list_bounds[2];
    let [mx, my] = mouse;
    let in_list = hit_in_rect(mx, my, list_bounds);
    let mut y = list_bounds[1] - scroll_y;
    let start_y = y;

    // 1. Create Slot Card
    if y + 16.0 >= list_bounds[1] - 2.0 && y <= list_bounds[1] + list_bounds[3] + 2.0 {
        canvas.text(
            draw,
            &fit_text(canvas, draw, &tr("rreturn.ui.group.slots_create"), (w - 16.0).max(20.0)),
            [x + 6.0, y + 3.0],
            UI_TEXT_SEC,
            false,
        );
    }
    y += 16.0;

    let raw_trimmed = ui.slot_input.trim();
    let input_non_empty = !raw_trimmed.is_empty();
    let input_valid = input_non_empty && is_valid_slot_name(raw_trimmed);
    let duplicate_exists =
        input_valid && ui.slots.iter().any(|s| s.exists && s.name == raw_trimmed);

    let notice: Option<(String, u32)> = if input_non_empty && !input_valid {
        Some((tr("rreturn.ui.slots.invalid_name"), UI_RED))
    } else if !ui.slots_can_save {
        Some((tr("rreturn.ui.slots.no_save_perm"), UI_RED))
    } else if duplicate_exists {
        Some((tr("rreturn.ui.slots.overwrite_hint"), UI_TEXT_SEC))
    } else {
        ui.slot_feedback
            .as_ref()
            .map(|(msg, err)| (msg.clone(), if *err { UI_RED } else { UI_GREEN }))
    };

    let create_h = if notice.is_some() { 45.0 } else { 32.0 };
    if y + create_h >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0 {
        draw_rounded_rect(canvas, draw, [x, y, w, create_h], 8.0, UI_CARD_BG);
        let btn_lbl = tr("rreturn.ui.slots.create_btn");
        let btn_w = (canvas.text_width(draw, &btn_lbl) + 18.0).clamp(58.0, (w * 0.36).max(60.0));
        let input_w = (w - 26.0 - btn_w).max(56.0);
        let input_rect = [x + 10.0, y + 6.0, input_w, 19.0];
        let btn_rect = [input_rect[0] + input_w + 6.0, y + 6.0, btn_w, 19.0];

        draw_rounded_rect(canvas, draw, input_rect, 6.0, UI_SEARCH_BG);
        let border_col = if input_non_empty && !input_valid {
            UI_RED
        } else if ui.slot_input_focused {
            UI_BLUE
        } else if in_list && hit_in_rect(mx, my, input_rect) {
            UI_DIVIDER
        } else {
            0
        };
        if border_col != 0 {
            draw_rounded_border(canvas, draw, input_rect, 6.0, border_col);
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

        let clr_rect = [input_rect[0] + input_rect[2] - 14.0, input_rect[1] + 3.0, 13.0, 13.0];
        if ui.slot_input.is_empty() {
            let ph = fit_text(
                canvas,
                draw,
                &tr("rreturn.ui.slots.name_placeholder"),
                input_rect[2] - 14.0,
            );
            canvas.text(
                draw,
                &ph,
                [input_rect[0] + 7.0, input_rect[1] + 5.5],
                UI_TEXT_MUTED,
                false,
            );
            if ui.slot_input_focused {
                canvas.fill(
                    draw,
                    [input_rect[0] + 7.0, input_rect[1] + 5.0, 1.0, 9.0],
                    UI_BLUE,
                );
            }
        } else {
            let txt = fit_text(canvas, draw, &ui.slot_input, input_rect[2] - 24.0);
            canvas.text(
                draw,
                &txt,
                [input_rect[0] + 7.0, input_rect[1] + 5.5],
                UI_TEXT_PRI,
                false,
            );
            if ui.slot_input_focused {
                let cw = canvas.text_width(draw, &txt);
                canvas.fill(
                    draw,
                    [input_rect[0] + 7.0 + cw + 1.0, input_rect[1] + 5.0, 1.0, 9.0],
                    UI_BLUE,
                );
            }
            let c_hov = in_list && hit_in_rect(mx, my, clr_rect);
            draw_ui_icon_sized(
                canvas,
                draw,
                UiIcon::Close,
                clr_rect[0] + 2.0,
                clr_rect[1] + 2.0,
                9.0,
                if c_hov { UI_RED } else { UI_TEXT_SEC },
            );
            push_clipped_region(
                regions,
                list_bounds,
                HitRegion {
                    tag: "slot.input_clear".to_owned(),
                    rect: clr_rect,
                    action: HitAction::ClearSlotInput,
                },
            );
        }

        let btn_enabled = ui.slots_can_save && input_valid;
        let b_hov = in_list && hit_in_rect(mx, my, btn_rect);
        let b_bg = if !btn_enabled {
            UI_PILL_BG
        } else if b_hov {
            UI_BLUE
        } else {
            UI_BLUE_SOFT
        };
        let b_fg = if !btn_enabled {
            UI_TEXT_MUTED
        } else if b_hov {
            UI_TEXT_PRI
        } else {
            UI_BLUE
        };
        draw_pill(
            canvas,
            draw,
            btn_rect,
            &fit_text(canvas, draw, &btn_lbl, btn_rect[2] - 8.0),
            b_bg,
            b_fg,
        );
        push_clipped_region(
            regions,
            list_bounds,
            HitRegion {
                tag: "slot.create".to_owned(),
                rect: btn_rect,
                action: HitAction::CreateSlotFromInput,
            },
        );

        if let Some((msg, col)) = notice {
            canvas.text(
                draw,
                &fit_text(canvas, draw, &msg, (w - 20.0).max(20.0)),
                [x + 10.0, y + 30.0],
                col,
                false,
            );
        }
    }
    y += create_h + 7.0;

    // 2. Saved Slots Section Header
    if y + 16.0 >= list_bounds[1] - 2.0 && y <= list_bounds[1] + list_bounds[3] + 2.0 {
        let ref_lbl = tr("rreturn.ui.slots.refresh");
        let ref_w = (canvas.text_width(draw, &ref_lbl) + 14.0).clamp(44.0, 92.0);
        let ref_rect = [x + w - ref_w - 4.0, y + 0.5, ref_w, 14.0];
        let r_hov = in_list && hit_in_rect(mx, my, ref_rect);
        draw_pill(
            canvas,
            draw,
            ref_rect,
            &fit_text(canvas, draw, &ref_lbl, ref_w - 8.0),
            if r_hov { UI_PILL_HOV } else { UI_PILL_BG },
            if r_hov { UI_TEXT_PRI } else { UI_TEXT_SEC },
        );
        push_clipped_region(
            regions,
            list_bounds,
            HitRegion {
                tag: "slot.refresh".to_owned(),
                rect: ref_rect,
                action: HitAction::RefreshSlots,
            },
        );
        let hdr_lbl = tr("rreturn.ui.group.slots_list");
        canvas.text(
            draw,
            &fit_text(canvas, draw, &hdr_lbl, (w - ref_w - 16.0).max(20.0)),
            [x + 6.0, y + 3.0],
            UI_TEXT_SEC,
            false,
        );
    }
    y += 18.0;

    if !ui.slots_can_admin {
        let bh = 26.0;
        if y + bh >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0 {
            draw_rounded_rect(canvas, draw, [x, y, w, bh], 7.0, UI_CARD_BG);
            draw_rounded_border(canvas, draw, [x, y, w, bh], 7.0, UI_RED_SOFT);
            canvas.text(
                draw,
                &fit_text(canvas, draw, &tr("rreturn.ui.slots.no_admin_perm"), (w - 20.0).max(20.0)),
                [x + 10.0, y + 9.0],
                UI_RED,
                false,
            );
        }
        y += bh + 6.0;
    }

    let entries = ui.slots.clone();
    for entry in &entries {
        let btns = slot_button_specs(ui, entry);
        let btn_widths: Vec<f32> = btns
            .iter()
            .map(|b| (canvas.text_width(draw, &b.label) + 14.0).max(36.0))
            .collect();
        let avail_w = (w - 20.0).max(60.0);
        let mut row_count = 1usize;
        let mut cur_row_w = 0.0f32;
        for &bw in &btn_widths {
            if cur_row_w > 0.0 && cur_row_w + 5.0 + bw > avail_w {
                row_count += 1;
                cur_row_w = bw;
            } else {
                cur_row_w = if cur_row_w == 0.0 { bw } else { cur_row_w + 5.0 + bw };
            }
        }
        let card_h = 30.0 + row_count as f32 * 18.0 + 3.0;

        if y + card_h >= list_bounds[1] - 4.0 && y <= list_bounds[1] + list_bounds[3] + 4.0 {
            draw_rounded_rect(canvas, draw, [x, y, w, card_h], 8.0, UI_CARD_BG);
            if entry.is_active {
                draw_rounded_border(canvas, draw, [x, y, w, card_h], 8.0, UI_BLUE_SOFT);
            }
            draw_ui_icon_sized(
                canvas,
                draw,
                UiIcon::Slots,
                x + 10.0,
                y + 5.5,
                11.0,
                if entry.is_active { UI_BLUE } else { UI_TEXT_SEC },
            );

            let title = entry.name.clone();
            let badge_lbl = if entry.is_active {
                Some(tr("rreturn.ui.slots.active_badge"))
            } else {
                None
            };
            let badge_w = badge_lbl
                .as_ref()
                .map_or(0.0, |b| canvas.text_width(draw, b) + 12.0);
            let title_max = (w - 34.0 - if badge_w > 0.0 { badge_w + 8.0 } else { 0.0 }).max(24.0);
            let fit_title = fit_text(canvas, draw, &title, title_max);
            canvas.text(draw, &fit_title, [x + 25.0, y + 6.5], UI_TEXT_PRI, false);
            if let Some(bl) = badge_lbl {
                let tw = canvas.text_width(draw, &fit_title);
                let bx = (x + 25.0 + tw + 6.0).min(x + w - badge_w - 10.0);
                draw_pill(
                    canvas,
                    draw,
                    [bx, y + 4.5, badge_w, 12.5],
                    &bl,
                    SLOT_BADGE_GREEN_BG,
                    UI_GREEN,
                );
            }

            let meta = format_slot_meta(entry);
            canvas.text(
                draw,
                &fit_text(canvas, draw, &meta, (w - 22.0).max(20.0)),
                [x + 10.0, y + 18.0],
                UI_TEXT_MUTED,
                false,
            );

            let mut bx = x + 10.0;
            let mut by = y + 30.0;
            for (idx, b) in btns.iter().enumerate() {
                let bw = btn_widths[idx].min(avail_w);
                if bx > x + 10.0 && bx + bw > x + w - 10.0 {
                    bx = x + 10.0;
                    by += 18.0;
                }
                let rect = [bx, by, bw, 15.5];
                let hov = in_list && hit_in_rect(mx, my, rect);
                draw_pill(
                    canvas,
                    draw,
                    rect,
                    &fit_text(canvas, draw, &b.label, bw - 8.0),
                    if hov { b.hov_bg } else { b.bg },
                    if hov { b.hov_fg } else { b.fg },
                );
                push_clipped_region(
                    regions,
                    list_bounds,
                    HitRegion {
                        tag: b.tag.clone(),
                        rect,
                        action: b.action.clone(),
                    },
                );
                bx += bw + 5.0;
            }
        }
        y += card_h + 6.0;
    }

    (y - start_y).max(0.0)
}
