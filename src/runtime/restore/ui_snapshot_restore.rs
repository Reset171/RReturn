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
use super::status_hud::status_hud_state_json;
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
use super::ui_snapshot_menus::*;


pub fn preopen_client_ui_on_server(
    srv: &mut Game<'_>,
    slot: &str,
    preloaded_ui: Option<Arc<ClientUiSnapshot>>,
    policy: &RollbackPolicy,
) -> (Option<Arc<ClientUiSnapshot>>, Option<i32>) {
    preopen_client_ui_on_server_opts(srv, slot, preloaded_ui, policy, true)
}

fn preopen_client_ui_on_server_opts(
    srv: &mut Game<'_>,
    slot: &str,
    preloaded_ui: Option<Arc<ClientUiSnapshot>>,
    policy: &RollbackPolicy,
    send_fence_now: bool,
) -> (Option<Arc<ClientUiSnapshot>>, Option<i32>) {
    let ui_arc = preloaded_ui.or_else(|| {
        if slot == "scrub" {
            return None;
        }
        match get_shared_disk_ui_slot(slot) {
            Some(Some(disk_ui)) => Some(Arc::new((*disk_ui).clone().to_live())),
            Some(None) => None,
            None => load_disk_client_ui_slot_only(&srv.world_root, slot),
        }
    });
    let srv_game_mode = if let Some(ref ui) = ui_arc
        && (has_server_menu_ui(ui) || policy.player_inventory || policy.player_abilities)
    {
        reopen_guest_container_on_server_opts(srv, ui, policy.player_inventory, true)
    } else {
        None
    };
    if send_fence_now {
        queue_owner_rollback_fence_on_server(srv);
    }
    (ui_arc, srv_game_mode)
}

pub fn publish_async_server_rollback_for_owner(
    srv: &mut Game<'_>,
    epoch: u64,
    slot: String,
    skip_client_ui: bool,
) {
    let owner_policy = resolve_local_client_policy(srv, false);
    let pre = if skip_client_ui {
        (None, None)
    } else {
        preopen_client_ui_on_server_opts(srv, &slot, None, &owner_policy, false)
    };
    store_pending_preopened_ui(epoch, slot, pre);
    let nonce = next_remote_fence_nonce();
    set_pending_owner_rollback_fence(nonce);
    if !send_owner_remote_fence(srv, nonce) {
        set_pending_owner_rollback_fence(0);
    }
    set_client_async_sync_pending(epoch);
    clear_server_async_rollback_in_progress();
}

pub fn restore_client_ui_on_rollback(
    game: &mut Game<'_>,
    ui: &ClientUiSnapshot,
    policy: &RollbackPolicy,
) {
    let _ = restore_client_ui_on_rollback_inner(game, ui, policy, false, None);
}

pub fn restore_client_ui_on_rollback_timed(
    game: &mut Game<'_>,
    ui: &ClientUiSnapshot,
    policy: &RollbackPolicy,
) -> (u64, u64) {
    restore_client_ui_on_rollback_inner(game, ui, policy, false, None)
}

pub fn restore_client_ui_on_rollback_preopened(
    game: &mut Game<'_>,
    ui: &ClientUiSnapshot,
    policy: &RollbackPolicy,
    preopened_srv_game_mode: Option<i32>,
) -> (u64, u64) {
    restore_client_ui_on_rollback_inner(game, ui, policy, false, Some(preopened_srv_game_mode))
}

pub fn restore_client_ui_on_scrub_commit(
    game: &mut Game<'_>,
    ui: &ClientUiSnapshot,
    policy: &RollbackPolicy,
) {
    let _ = restore_client_ui_on_rollback_inner(game, ui, policy, true, None);
}

fn restore_client_ui_on_rollback_inner(
    game: &mut Game<'_>,
    ui: &ClientUiSnapshot,
    policy: &RollbackPolicy,
    preserve_hands: bool,
    preopened_srv_game_mode: Option<Option<i32>>,
) -> (u64, u64) {
    let saved_cursor = get_scrub_real_cursor(game);
    arm_ui_mode_guard(6);
    let restore_items = policy.player_inventory;
    let restore_recipe_book = policy.player_recipe_book;
    let has_server_menu = has_server_menu_ui(ui);

    let mut poll_remote_ns: u64 = 0;
    let mut srv_game_mode = None;
    if let Some(pre_gm) = preopened_srv_game_mode {
        let remote_target = ui
            .container
            .or(ui.ender_open)
            .or(ui.craft_table)
            .or(ui.station.as_ref().map(|s| s.pos));
        if let Some(r) = game.remote.as_mut() {
            r.rreturn_set_use_target(remote_target);
        }
        let fence = take_owner_rollback_fence();
        let t_poll = std::time::Instant::now();
        if fence.is_some() && game.remote.is_some() {
            game.rreturn_drain_remote_until_fence(fence, false);
        } else {
            let _ = game.poll_remote();
        }
        poll_remote_ns = t_poll.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        srv_game_mode = pre_gm;
    } else {
        let fence = take_owner_rollback_fence();
        let t_poll1 = std::time::Instant::now();
        if fence.is_some() && game.remote.is_some() {
            game.rreturn_drain_remote_until_fence(fence, false);
        } else {
            let _ = game.poll_remote();
        }
        poll_remote_ns =
            poll_remote_ns.saturating_add(t_poll1.elapsed().as_nanos().min(u64::MAX as u128) as u64);
        if let Some(server) = &game.integrated
            && (has_server_menu || restore_items || policy.player_abilities)
        {
            let remote_target = ui
                .container
                .or(ui.ender_open)
                .or(ui.craft_table)
                .or(ui.station.as_ref().map(|s| s.pos));
            if let Some(r) = game.remote.as_mut() {
                r.rreturn_set_use_target(remote_target);
            }
            let ui_srv = ui.clone();
            let (gm_opt, reopen_fence) = server
                .call(move |srv| {
                    let gm = reopen_guest_container_on_server_opts(srv, &ui_srv, restore_items, false);
                    let n = next_remote_fence_nonce();
                    let fenced = send_owner_remote_fence(srv, n);
                    (gm, fenced.then_some(n))
                })
                .unwrap_or((None, None));
            srv_game_mode = gm_opt;
            let t_poll2 = std::time::Instant::now();
            if reopen_fence.is_some() && game.remote.is_some() {
                game.rreturn_drain_remote_until_fence(reopen_fence, false);
            } else {
                let _ = game.poll_remote();
            }
            poll_remote_ns = poll_remote_ns
                .saturating_add(t_poll2.elapsed().as_nanos().min(u64::MAX as u128) as u64);
        }
    }

    let t_apply = std::time::Instant::now();
    if policy.player_abilities
        && let Some(gm) = srv_game_mode
        && gm != game.mode_id()
    {
        game.set_mode_id(gm);
    }
    apply_client_ui_exact(game, ui, restore_items, restore_recipe_book, false);
    if restore_items {
        if !preserve_hands {
            game.rreturn_sync_hands_to_inventory();
        }
        game.rreturn_sync_creative_cache();
    }
    if !game.rreturn_pointer_captured() {
        game.rreturn_set_cursor_pos(saved_cursor[0], saved_cursor[1]);
    }
    let ui_apply_ns = t_apply.elapsed().as_nanos().min(u64::MAX as u128) as u64;
    (poll_remote_ns, ui_apply_ns)
}

pub fn ui_state_json(game: &Game<'_>) -> serde_json::Value {
    let s = capture_client_ui_snapshot(game);
    let mut creative_tabs = serde_json::Map::new();
    let mut creative_slot0 = serde_json::Value::Null;
    if game.screen == Screen::Creative {
        let (sw, sh) = game.gui_size();
        let ox = ((sw - horizon_client::creative::Creative::WIDTH) * 0.5).trunc();
        let oy = ((sh - horizon_client::creative::Creative::HEIGHT) * 0.5).trunc();
        for t in &game.creative_screen.tabs {
            if game.creative_screen.on_page(t) {
                let (tx, ty) = horizon_client::creative::Creative::tab_position(t);
                creative_tabs.insert(
                    t.id.clone(),
                    serde_json::json!([
                        (ox + tx + 13.0).round() as i32,
                        (oy + ty + 14.0).round() as i32
                    ]),
                );
            }
        }
        creative_slot0 = serde_json::json!([
            (ox + 9.0 + 8.0).round() as i32,
            (oy + 18.0 + 8.0).round() as i32
        ]);
    }
    let mut out = serde_json::json!({
        "screen": s.screen.as_str(),
        "creative_tab": s.creative_tab_id,
        "creative_selected": s.creative_selected,
        "creative_page": s.creative_page,
        "creative_scroll": s.creative_scroll,
        "creative_search": s.creative_search,
        "creative_search_cursor": s.creative_search_cursor,
        "creative_tabs": creative_tabs,
        "creative_slot0": creative_slot0,
        "chat_input": s.chat_input,
        "chat_cursor": s.chat_cursor,
        "chat_draft": s.chat_draft.as_ref().map(|(t, c)| serde_json::json!([t, c])),
        "chat_log": s.chat_log.iter().map(|e| Text::from(e.component.clone()).plain()).collect::<Vec<_>>(),
        "chat_recent": s.chat_sent_recent,
        "carried": s.carried.as_ref().map(|st| st.item.to_string()),
        "carried_count": s.carried.as_ref().map(|st| st.count).unwrap_or(0),
        "craft_size": s.craft_size,
        "craft_grid_items": s.craft_grid.iter().map(|it| it.as_ref().map(|st| serde_json::json!([st.item.to_string(), st.count]))).collect::<Vec<_>>(),
        "craft_result": s.craft_result.as_ref().map(|st| serde_json::json!([st.item.to_string(), st.count])),
        "craft_table": s.craft_table,
        "container": s.container,
        "container_be": game.container.and_then(|pos| game.world.block_entities.get(&pos)).map(|be| match be {
            BlockEntity::Furnace(f) => serde_json::json!({
                "kind": "furnace",
                "lit_remaining": f.lit_remaining,
                "lit_total": f.lit_total,
                "cooking_timer": f.cooking_timer,
                "cooking_total": f.cooking_total,
                "items": f.items.iter().map(|it| it.as_ref().map(|st| serde_json::json!([st.item.to_string(), st.count]))).collect::<Vec<_>>(),
            }),
            BlockEntity::Brewing(b) => serde_json::json!({
                "kind": "brewing",
                "brew_time": b.brew_time,
                "total_brew_time": b.total_brew_time,
                "fuel": b.fuel,
                "total_fuel": b.total_fuel,
            }),
            BlockEntity::Crafter(c) => serde_json::json!({
                "kind": "crafter",
                "disabled": c.disabled,
                "triggered": c.triggered,
                "crafting_ticks": c.crafting_ticks,
            }),
            BlockEntity::Chest(items) => serde_json::json!({
                "kind": "chest",
                "count": items.iter().filter(|x| x.is_some()).count(),
            }),
            _ => serde_json::json!({ "kind": "other" }),
        }),
        "ender_open": s.ender_open,
        "gamemode_switcher_selected": s.gamemode_switcher_selected,
        "client_game_mode": game.mode_id(),
        "creative": game.creative,
        "xp_level": game.experience.level,
        "xp_progress": game.experience.progress,
        "station_kind": s.station.as_ref().map(|st| st.kind.clone()),
        "anvil_name": s.station.as_ref().map(|st| st.anvil_name.clone()),
        "station_inputs": s.station.as_ref().map(|st| st.inputs.iter().map(|it| it.as_ref().map(|i| i.item.to_string())).collect::<Vec<_>>()),
        "sign_edit": s.sign_edit.as_ref().map(|se| serde_json::json!({
            "pos": se.pos,
            "line": se.line,
            "lines": se.lines,
            "edit_value": se.edit_value,
            "edit_cursor": se.edit_cursor,
        })),
        "book": s.book.as_ref().map(|bk| match bk {
            BookScreenSnapshot::Edit { page, page_value, title_value, signing, .. } => serde_json::json!({
                "mode": "edit", "page": page, "page_value": page_value, "title_value": title_value, "signing": signing
            }),
            BookScreenSnapshot::View { page, lectern, .. } => serde_json::json!({
                "mode": "view", "page": page, "lectern": lectern
            }),
        }),
        "command_block": s.command_block.as_ref().map(|cb| serde_json::json!({
            "pos": cb.pos, "command": cb.command, "cursor": cb.cursor
        })),
        "text_input_focused": is_text_input_focused(game),
        "pointer_captured": game.rreturn_pointer_captured(),
        "scrubbing": is_scrubbing(),
    });
    if let Some(map) = out.as_object_mut() {
        let (vis_hands, _) = game.rreturn_hand_visual_state();
        let real_cur = get_scrub_real_cursor(game);
        let eff_cur = if is_scrubbing() {
            get_scrub_virtual_cursor()
                .map(|vc| clamp_virtual_cursor_to_gui(game, vc))
                .unwrap_or(real_cur)
        } else {
            real_cur
        };
        let size = game.renderer.as_ref().map_or_else(
            || {
                game.window
                    .as_ref()
                    .map_or([1280, 720], |w| w.inner_size().into())
            },
            |r| [r.config.width, r.config.height],
        );
        let batch = HudBatch::new(size, game.settings.gui_scale_inputs());
        let hovered_slot = if matches!(game.screen, Screen::Inventory | Screen::Creative) {
            game.slot_at(&batch, eff_cur[0], eff_cur[1])
        } else {
            None
        };
        let hovered_stack = hovered_slot.and_then(|slot| {
            if game.screen == Screen::Creative && !game.creative_screen.tab().inventory {
                if slot >= horizon_client::creative::Creative::DISPLAY {
                    let first = game.creative_screen.first_row(&game.pack.names);
                    let idx = first * 9 + slot - horizon_client::creative::Creative::DISPLAY;
                    game.creative_screen
                        .items(&game.pack.names)
                        .get(idx)
                        .cloned()
                } else {
                    game.inventory.get(slot).and_then(|st| st.clone())
                }
            } else {
                game.ghost_stack(slot).or_else(|| game.slot_view(slot))
            }
        });
        let hovered_creative_tab = if game.screen == Screen::Creative {
            let (ox, oy) = Game::creative_origin(&batch);
            let tabs = game.creative_screen.tab_headers();
            horizon_client::creative::Creative::hovered_tab(
                &tabs,
                game.creative_screen.page,
                (ox, oy),
                (eff_cur[0], eff_cur[1]),
            )
            .and_then(|i| tabs.get(i))
            .map(|t| t.id.clone())
        } else {
            None
        };
        map.insert("perspective".into(), serde_json::json!(s.perspective));
        map.insert(
            "perspective_name".into(),
            serde_json::json!(match s.perspective {
                1 => "third_person_back",
                2 => "third_person_front",
                _ => "first_person",
            }),
        );
        map.insert("cursor".into(), serde_json::json!(real_cur));
        map.insert("effective_cursor".into(), serde_json::json!(eff_cur));
        map.insert("virtual_cursor".into(), serde_json::json!(get_scrub_virtual_cursor()));
        map.insert(
            "inv_drag_slots".into(),
            serde_json::json!(game.inv_drag.as_ref().map(|(_, slots)| slots.clone())),
        );
        map.insert("hovered_slot".into(), serde_json::json!(hovered_slot));
        map.insert(
            "hovered_item".into(),
            serde_json::json!(hovered_stack.as_ref().map(|st| st.item.to_string())),
        );
        map.insert(
            "hovered_item_count".into(),
            serde_json::json!(hovered_stack.as_ref().map(|st| st.count).unwrap_or(0)),
        );
        map.insert(
            "hovered_creative_tab".into(),
            serde_json::json!(hovered_creative_tab),
        );
        map.insert(
            "visible_main_hand".into(),
            serde_json::json!(vis_hands[0].1.as_ref().map(|st| st.item.to_string())),
        );
        map.insert(
            "visible_off_hand".into(),
            serde_json::json!(vis_hands[1].1.as_ref().map(|st| st.item.to_string())),
        );
        map.insert(
            "world_loading".into(),
            serde_json::json!(game.rreturn_is_world_loading()),
        );
        map.insert("nether_lighting".into(), serde_json::json!(game.rreturn_nether_lighting()));
        map.insert("overworld_skybox".into(), serde_json::json!(game.rreturn_overworld_skybox()));
        map.insert("ambient_light".into(), serde_json::json!(game.rreturn_ambient_light()));
        map.insert("sky_light".into(), serde_json::json!(game.streaming.sky_light));
        map.insert("nether_shading".into(), serde_json::json!(game.streaming.nether_shading));
        map.insert("world_min_y".into(), serde_json::json!(game.world.shape.min_y));
        map.insert("world_height".into(), serde_json::json!(game.world.shape.height));
        map.insert("remote_level".into(), serde_json::json!(game.rreturn_remote_level()));
        map.insert("lightmap_sky15_rgb".into(), serde_json::json!(game.rreturn_lightmap_sky15_rgb()));
        map.insert("yaw".into(), serde_json::json!(game.yaw));
        map.insert("pitch".into(), serde_json::json!(game.pitch));
        map.insert("mobs_count".into(), serde_json::json!(game.mobs.len()));
        let merch = s.station.as_ref().and_then(|st| st.merchant.as_ref());
        map.insert(
            "station_result".into(),
            serde_json::json!(s.station.as_ref().and_then(|st| st.result.as_ref().map(|i| i.item.to_string()))),
        );
        map.insert("station_merchant_open".into(), serde_json::json!(merch.is_some()));
        map.insert(
            "station_merchant_offers".into(),
            serde_json::json!(merch.map(|m| m.offers.len())),
        );
        map.insert(
            "station_merchant_level".into(),
            serde_json::json!(merch.map(|m| m.level)),
        );
        map.insert(
            "station_merchant_xp".into(),
            serde_json::json!(merch.map(|m| m.xp)),
        );
        map.insert(
            "station_merchant_scroll".into(),
            serde_json::json!(merch.map(|m| m.scroll)),
        );
        map.insert(
            "station_merchant_focused".into(),
            serde_json::json!(merch.and_then(|m| m.focused)),
        );
        map.insert(
            "station_merchant_selection_hint".into(),
            serde_json::json!(merch.map(|m| m.selection_hint)),
        );
        map.insert("status_hud".into(), status_hud_state_json());
    }
    out
}
