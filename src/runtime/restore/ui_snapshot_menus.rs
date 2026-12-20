use super::super::{
    chat::ChatDraft,
    game_mode::mode_from_id,
    Screen, Game,
};
use super::policy::RollbackPolicy;
use super::scrub::is_scrubbing;
use super::scrub_timeline::with_scrub_ring;
use super::scrub_hud::{
    clamp_virtual_cursor_to_gui, get_scrub_real_cursor, get_scrub_virtual_cursor,
};
use super::storage::slot_dir;
use super::types::*;
use horizon_client::{
    chat::{self, ChatSource},
    containers::BlockEntity,
    game_mode_switcher::GameModeSwitcher,
    hud::HudBatch,
    items::ItemStack,
    text::Text,
};
use horizon_protocol::packets::play::{self, Clientbound as C};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use super::ui_snapshot::*;
use super::ui_snapshot_chat::*;

pub fn capture_client_ui_snapshot(game: &Game<'_>) -> ClientUiSnapshot {
    sync_chat_journal(game);
    let chat_log = snapshot_chat_journal_entries();
    let chat_sent_recent: Vec<String> = game.ui.chat.recent.iter().cloned().collect();
    let creative_tab_id = game
        .creative_screen
        .tabs
        .get(game.creative_screen.selected)
        .map(|t| t.id.clone());
    let chat = game.ui.chat_screen.as_ref();
    let mut station = game.rreturn_capture_station_ui();
    if let Some(st) = station.as_mut()
        && let Some(m) = st.merchant.as_mut()
        && m.mob_uuid.is_none()
    {
        m.mob_uuid = game.rreturn_merchant_mob_uuid();
    }
    ClientUiSnapshot {
        screen: UiScreenKind::from_screen(game.screen),
        creative_tab_id,
        creative_selected: game.creative_screen.selected,
        creative_page: game.creative_screen.page,
        creative_scroll: game.creative_screen.scroll,
        creative_search: game.creative_screen.search.edit.value.clone(),
        creative_search_cursor: game.creative_screen.search.edit.cursor,
        creative_search_highlight: game.creative_screen.search.edit.highlight,
        chat_input: chat.map(|c| c.input.value.clone()).unwrap_or_default(),
        chat_cursor: chat.map(|c| c.input.cursor).unwrap_or(0),
        chat_highlight: chat.map(|c| c.input.highlight).unwrap_or(0),
        chat_display: chat.map(|c| c.input.display).unwrap_or(0),
        chat_draft: game
            .ui
            .chat_draft
            .as_ref()
            .map(|d| (d.text.clone(), d.command)),
        chat_draft_shown: game.ui.chat_draft_shown,
        in_bed_chat: game.ui.in_bed_chat,
        has_chat_log: true,
        chat_log,
        chat_sent_recent,
        carried: game.carried.clone(),
        craft_grid: game.craft_grid.clone(),
        craft_result: game.rreturn_craft_result(),
        craft_size: game.craft_size,
        craft_table: game.rreturn_craft_table_pos(),
        container: game.container.map(|p| [p.0, p.1, p.2]),
        open_container_slots: game
            .open_container_slots
            .map(|(p, n)| ([p.0, p.1, p.2], n)),
        ender_open: game.ender_open.map(|(p, _)| [p.0, p.1, p.2]),
        station,
        recipe_ui: game.rreturn_capture_recipe_ui(),
        recipe_book_open: game.level.recipe_book.open,
        recipe_book_filtering: game.level.recipe_book.filtering,
        mount_menu: game.rreturn_capture_mount_menu(),
        sign_edit: game.rreturn_capture_sign_edit(),
        book: game.rreturn_capture_book(),
        command_block: game.rreturn_capture_command_block_ui(),
        gamemode_switcher_selected: (game.screen == Screen::GameModeSwitcher)
            .then(|| game.gamemode_switcher.as_ref().map(|s| s.selected.id()))
            .flatten(),
        perspective: game.rreturn_camera_type(),
    }
}


pub fn ui_find_local_guest(srv: &Game<'_>) -> Option<(usize, u32)> {
    let host = srv.lan.as_ref()?;
    let target = srv
        .serving
        .as_ref()
        .map(|s| s.owner)
        .or_else(|| host.owner.as_ref().map(|o| o.uuid));
    let gi = target
        .and_then(|u| host.hub.guests.iter().position(|g| g.uuid == u))
        .or_else(|| (!host.hub.guests.is_empty()).then_some(0))?;
    Some((gi, host.hub.guests[gi].conn))
}

pub fn has_server_menu_ui(ui: &ClientUiSnapshot) -> bool {
    ui.station.is_some()
        || ui.craft_table.is_some()
        || ui.container.is_some()
        || ui.ender_open.is_some()
        || ui.mount_menu.is_some()
        || matches!(
            &ui.book,
            Some(BookScreenSnapshot::View {
                lectern: Some(_),
                ..
            })
        )
        || (ui.screen == UiScreenKind::CommandBlock && ui.command_block.is_some())
}

pub fn reopen_guest_container_on_server_opts(
    srv: &mut Game<'_>,
    ui: &ClientUiSnapshot,
    restore_items: bool,
    after_rollback: bool,
) -> Option<i32> {
    let Some((gi, conn)) = ui_find_local_guest(srv) else {
        return None;
    };
    let guest_mode = srv.lan.as_ref().map(|host| host.hub.guests[gi].game_mode);
    let opening_menu = has_server_menu_ui(ui);

    if after_rollback && !opening_menu {
        if !restore_items {
            return guest_mode;
        }
        let items_match = srv.lan.as_ref().is_some_and(|host| {
            let g = &host.hub.guests[gi];
            g.carried == ui.carried
                && (0..4).all(|i| {
                    g.craft_grid[i].as_ref() == ui.craft_grid.get(i).and_then(|o| o.as_ref())
                })
        });
        if items_match {
            return guest_mode;
        }
    }

    let saved_held = if opening_menu {
        srv.lan.as_mut().map(|host| {
            host.hub.guests.update(gi, |g| {
                let carried = g.carried.take();
                let craft_grid = g.craft_grid.clone();
                let craft_result = g.craft_result.take();
                g.craft_grid.fill(None);
                (carried, craft_grid, craft_result)
            })
        })
    } else {
        None
    };

    if let Some(st) = &ui.station {
        let mut st_open = st.clone();
        if !restore_items {
            for slot in &mut st_open.inputs {
                *slot = None;
            }
            st_open.result = None;
        }
        let _ = srv.rreturn_lan_reopen_station(conn, &st_open);
    } else if let Some(pos) = ui.craft_table {
        let mut grid = if restore_items {
            ui.craft_grid.clone()
        } else {
            vec![None; 9]
        };
        grid.resize(9, None);
        let _ = srv.lan_open_crafting_with(conn, pos, grid);
    } else if let Some(pos) = ui.container.or(ui.ender_open) {
        let _ = srv.lan_open_container(conn, (pos[0], pos[1], pos[2]));
    } else if let Some(mm) = &ui.mount_menu {
        srv.lan_open_mount(conn, mm.mob);
    } else if let Some(BookScreenSnapshot::View {
        lectern: Some(pos),
        ..
    }) = &ui.book
    {
        srv.lan_open_lectern(conn, (pos[0], pos[1], pos[2]));
    } else if ui.screen == UiScreenKind::CommandBlock
        && let Some(cb) = &ui.command_block
    {
        srv.lan_open_command_block(conn, (cb.pos[0], cb.pos[1], cb.pos[2]));
    }

    if let Some(host) = srv.lan.as_mut() {
        if restore_items {
            let _ = host.hub.guests.update(gi, |g| {
                g.carried = ui.carried.clone();
                if ui.craft_table.is_none() && ui.station.is_none() {
                    for i in 0..4 {
                        g.craft_grid[i] = ui.craft_grid.get(i).cloned().flatten();
                    }
                }
            });
            if opening_menu {
                let cursor = host.hub.stack(&ui.carried);
                host.hub.guests[gi].send(&C::SetCursorItem(play::SetCursorItem {
                    item: cursor,
                }));
            } else {
                host.hub.send_inventory(gi);
            }
        } else if let Some((prev_carried, prev_craft_grid, prev_craft_result)) = saved_held {
            let cursor = host.hub.stack(&prev_carried);
            let _ = host.hub.guests.update(gi, |g| {
                g.carried = prev_carried;
                g.craft_grid = prev_craft_grid;
                g.craft_result = prev_craft_result;
            });
            host.hub.guests[gi].send(&C::SetCursorItem(play::SetCursorItem {
                item: cursor,
            }));
        }
        if ui.container.is_some() {
            host.hub.sync_containers(&srv.world);
        }
    }
    guest_mode
}

pub fn apply_client_ui_exact(
    game: &mut Game<'_>,
    ui: &ClientUiSnapshot,
    restore_items: bool,
    restore_recipe_book: bool,
    is_scrub_preview: bool,
) {
    let hint = current_client_policy_hint(game, is_scrub_preview);
    if hint.client_chat {
        apply_chat_history_from_snapshot(game, ui, !is_scrub_preview);
        game.ui.chat_draft = ui.chat_draft.as_ref().map(|(text, command)| ChatDraft {
            text: text.clone(),
            command: *command,
        });
        game.ui.chat_draft_shown = ui.chat_draft_shown;
        game.ui.in_bed_chat = ui.in_bed_chat;
    }

    if ui.screen != UiScreenKind::Chat {
        game.ui.chat_screen = None;
    }
    if ui.sign_edit.is_none() {
        game.rreturn_restore_sign_edit(None);
    }
    if ui.book.is_none() {
        game.rreturn_restore_book(None);
    }
    if ui.screen != UiScreenKind::CommandBlock {
        game.rreturn_restore_command_block_ui(None);
    }
    if ui.screen != UiScreenKind::GameModeSwitcher {
        game.gamemode_switcher = None;
    }
    if hint.client_camera {
        game.rreturn_set_camera_type(ui.perspective);
    }

    match ui.screen {
        UiScreenKind::Creative => {
            close_client_container_local(game);
            game.refresh_creative_tabs();
            game.refresh_saved_hotbars();
            if !game.creative_screen.tabs.is_empty() {
                game.creative_screen.set_page(ui.creative_page);
                let idx = ui
                    .creative_tab_id
                    .as_ref()
                    .and_then(|id| game.creative_screen.tabs.iter().position(|t| &t.id == id))
                    .unwrap_or_else(|| {
                        ui.creative_selected
                            .min(game.creative_screen.tabs.len().saturating_sub(1))
                    });
                if game.creative_screen.selected != idx {
                    game.creative_screen.select(idx);
                }
                game.creative_screen.page = ui
                    .creative_page
                    .min(game.creative_screen.pages().saturating_sub(1));
            }
            game.creative_screen.scroll = ui.creative_scroll;
            game.creative_screen.search.set_value(&ui.creative_search);
            let max_c = ui.creative_search.chars().count();
            game.creative_screen.search.edit.cursor = ui.creative_search_cursor.min(max_c);
            game.creative_screen.search.edit.highlight = ui.creative_search_highlight.min(max_c);
            game.set_screen(Screen::Creative);
            game.build_screen();
            if !is_scrub_preview {
                game.capture(false);
            }
        }
        UiScreenKind::Inventory => {
            if is_scrub_preview
                && let Some(r) = game.remote.as_mut()
                && (ui.station.is_some()
                    || ui.container.is_some()
                    || ui.ender_open.is_some()
                    || ui.craft_table.is_some()
                    || ui.craft_size >= 3
                    || ui.mount_menu.is_some())
            {
                r.rreturn_clear_remote_menu();
            }
            if let Some(st) = &ui.station {
                let mut st_apply = st.clone();
                if !restore_items {
                    for s in &mut st_apply.inputs {
                        *s = None;
                    }
                    st_apply.result = None;
                }
                game.container = None;
                game.open_container_slots = None;
                game.ender_open = None;
                game.craft_table = None;
                game.rreturn_apply_mount_client_ui(None);
                game.rreturn_apply_station_client_ui(&st_apply);
            } else if let Some(mm) = &ui.mount_menu {
                let mut mm_apply = mm.clone();
                if !restore_items {
                    mm_apply.saddle = None;
                    mm_apply.armor = None;
                    for s in &mut mm_apply.items {
                        *s = None;
                    }
                }
                game.station = None;
                game.container = None;
                game.open_container_slots = None;
                game.ender_open = None;
                game.craft_table = None;
                game.rreturn_apply_mount_client_ui(Some(&mm_apply));
            } else if ui.container.is_some()
                || ui.ender_open.is_some()
                || ui.craft_table.is_some()
                || ui.craft_size >= 3
            {
                game.station = None;
                game.rreturn_apply_mount_client_ui(None);
                if ui.container.is_some() || ui.ender_open.is_some() {
                    if ui.container.is_some() || game.container.is_none() || is_scrub_preview {
                        game.container = ui.container.map(|p| (p[0], p[1], p[2]));
                    }
                    if let Some((p, n)) = ui.open_container_slots {
                        game.open_container_slots = Some(((p[0], p[1], p[2]), n));
                    }
                    game.ender_open = ui.ender_open.map(|p| {
                        let key = (p[0], p[1], p[2]);
                        (key, game.world.block_entities.generation(&key))
                    });
                    game.craft_table = None;
                    game.craft_size = ui.craft_size.max(2);
                } else {
                    game.container = None;
                    game.open_container_slots = None;
                    game.ender_open = None;
                    game.craft_table = if game.remote.is_none() || is_scrub_preview {
                        ui.craft_table
                    } else {
                        None
                    };
                    game.craft_size = ui.craft_size.max(3);
                }
            } else {
                close_client_container_local(game);
                game.station = None;
                game.container = None;
                game.open_container_slots = None;
                game.ender_open = None;
                game.craft_table = None;
                game.rreturn_apply_mount_client_ui(None);
                game.craft_size = 2;
            }
            if restore_recipe_book {
                game.level.recipe_book.open = ui.recipe_book_open;
                game.level.recipe_book.filtering = ui.recipe_book_filtering;
                game.rreturn_restore_recipe_ui(&ui.recipe_ui);
            }
            game.set_screen(Screen::Inventory);
            game.build_screen();
            if !is_scrub_preview {
                game.capture(false);
            }
        }
        UiScreenKind::Chat => {
            close_client_container_local(game);
            let preserve_draft = ui.chat_draft.as_ref().map(|(t, c)| ChatDraft {
                text: t.clone(),
                command: *c,
            });
            let preserve_shown = ui.chat_draft_shown;
            if game.screen != Screen::Chat || game.ui.chat_screen.is_none() {
                game.begin_chat_screen(&ui.chat_input, false);
            }
            if let Some(cs) = game.ui.chat_screen.as_mut() {
                let max_c = ui.chat_input.chars().count();
                cs.input.value = ui.chat_input.clone();
                cs.input.cursor = ui.chat_cursor.min(max_c);
                cs.input.highlight = ui.chat_highlight.min(max_c);
                cs.input.display = ui.chat_display.min(max_c);
                cs.input.focused = true;
            }
            game.ui.chat_draft = preserve_draft;
            game.ui.chat_draft_shown = preserve_shown;
            game.set_screen(Screen::Chat);
            if !is_scrub_preview {
                game.capture(false);
            }
        }
        UiScreenKind::CommandBlock => {
            close_client_container_local(game);
            game.rreturn_restore_command_block_ui(ui.command_block.as_ref());
            if !is_scrub_preview {
                game.capture(false);
            }
        }
        UiScreenKind::Playing => {
            if game.screen != Screen::Playing {
                close_client_container_local(game);
                game.set_screen(Screen::Playing);
            } else if ui.sign_edit.is_none() && ui.book.is_none() {
                close_client_container_local(game);
            }
            if let Some(se) = &ui.sign_edit {
                game.rreturn_restore_sign_edit(Some(se));
            } else if let Some(bk) = &ui.book {
                game.rreturn_restore_book(Some(bk));
            } else if !is_scrub_preview && !game.rreturn_pointer_captured() {
                game.capture(true);
            }
        }
        UiScreenKind::GameModeSwitcher => {
            close_client_container_local(game);
            let cur_mode = mode_from_id(game.mode_id());
            let selected_mode = ui.gamemode_switcher_selected.map(mode_from_id);
            let mut switcher = GameModeSwitcher::new(cur_mode, game.previous_mode);
            if is_scrub_preview {
                let (gw, gh) = game.gui_size();
                let [cx, cy] = get_scrub_virtual_cursor()
                    .map(|vc| clamp_virtual_cursor_to_gui(game, vc))
                    .unwrap_or_else(|| game.cursor());
                switcher.hover(gw as i32, gh as i32, (cx as i32, cy as i32));
            }
            if let Some(sel) = selected_mode {
                switcher.selected = sel;
            }
            game.gamemode_switcher = Some(switcher);
            game.set_screen(Screen::GameModeSwitcher);
            if !is_scrub_preview {
                game.capture(false);
            }
        }
        _ => {
            close_client_container_local(game);
            game.set_screen(Screen::Playing);
            if !is_scrub_preview && !game.rreturn_pointer_captured() {
                game.capture(true);
            }
        }
    }

    if restore_items {
        game.carried = ui.carried.clone();
        if ui.craft_table.is_some() || ui.craft_size >= 3 || ui.station.is_none() {
            let need = ui.craft_grid.len().max(game.craft_size * game.craft_size);
            if game.craft_grid.len() < need {
                game.craft_grid.resize(need, None);
            }
            for (i, slot) in game.craft_grid.iter_mut().enumerate() {
                *slot = ui.craft_grid.get(i).cloned().flatten();
            }
            if ui.screen == UiScreenKind::Inventory
                && (is_scrub_preview
                    || (game.rreturn_craft_result().is_none() && ui.craft_result.is_some()))
            {
                game.rreturn_set_craft_result(ui.craft_result.clone());
            }
        }
    }
}

