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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum UiScreenKind {
    #[default]
    Playing,
    GameModeSwitcher,
    EmoteWheel,
    Paused,
    Options,
    Chat,
    Creative,
    Inventory,
    Dead,
    Stats,
    Advancements,
    WorldOptions,
    Friends,
    Social,
    CommandBlock,
    BlockEditor,
    ServerLinks,
    ConfirmLink,
    DialogWarning,
    DebugOptions,
    HudEditor,
    Win,
    Mod,
    Studio,
}

impl UiScreenKind {
    pub fn from_screen(screen: Screen) -> Self {
        match screen {
            Screen::Playing => Self::Playing,
            Screen::GameModeSwitcher => Self::GameModeSwitcher,
            Screen::EmoteWheel => Self::EmoteWheel,
            Screen::Paused => Self::Paused,
            Screen::Options => Self::Options,
            Screen::Chat => Self::Chat,
            Screen::Creative => Self::Creative,
            Screen::Inventory => Self::Inventory,
            Screen::Dead => Self::Dead,
            Screen::Stats => Self::Stats,
            Screen::Advancements => Self::Advancements,
            Screen::WorldOptions => Self::WorldOptions,
            Screen::Friends => Self::Friends,
            Screen::Social => Self::Social,
            Screen::CommandBlock => Self::CommandBlock,
            Screen::BlockEditor => Self::BlockEditor,
            Screen::ServerLinks => Self::ServerLinks,
            Screen::ConfirmLink => Self::ConfirmLink,
            Screen::DialogWarning => Self::DialogWarning,
            Screen::DebugOptions => Self::DebugOptions,
            Screen::HudEditor => Self::HudEditor,
            Screen::Win => Self::Win,
            Screen::Mod => Self::Mod,
            Screen::Studio => Self::Studio,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Playing => "playing",
            Self::GameModeSwitcher => "game_mode_switcher",
            Self::EmoteWheel => "emote_wheel",
            Self::Paused => "paused",
            Self::Options => "options",
            Self::Chat => "chat",
            Self::Creative => "creative",
            Self::Inventory => "inventory",
            Self::Dead => "dead",
            Self::Stats => "stats",
            Self::Advancements => "advancements",
            Self::WorldOptions => "world_options",
            Self::Friends => "friends",
            Self::Social => "social",
            Self::CommandBlock => "command_block",
            Self::BlockEditor => "block_editor",
            Self::ServerLinks => "server_links",
            Self::ConfirmLink => "confirm_link",
            Self::DialogWarning => "dialog_warning",
            Self::DebugOptions => "debug_options",
            Self::HudEditor => "hud_editor",
            Self::Win => "win",
            Self::Mod => "mod",
            Self::Studio => "studio",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessageSnapshot {
    pub component: serde_json::Value,
    pub source: u8,
    pub has_indicator: bool,
    pub added_tick: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClientUiSnapshot {
    pub screen: UiScreenKind,
    pub creative_tab_id: Option<String>,
    pub creative_selected: usize,
    pub creative_page: u32,
    pub creative_scroll: f32,
    pub creative_search: String,
    pub creative_search_cursor: usize,
    pub creative_search_highlight: usize,
    pub chat_input: String,
    pub chat_cursor: usize,
    pub chat_highlight: usize,
    pub chat_display: usize,
    pub chat_draft: Option<(String, bool)>,
    pub chat_draft_shown: bool,
    pub in_bed_chat: bool,
    pub has_chat_log: bool,
    pub chat_log: Vec<ChatMessageSnapshot>,
    pub chat_sent_recent: Vec<String>,
    pub carried: Option<ItemStack>,
    pub craft_grid: Vec<Option<ItemStack>>,
    pub craft_result: Option<ItemStack>,
    pub craft_size: usize,
    pub craft_table: Option<[i32; 3]>,
    pub container: Option<[i32; 3]>,
    pub open_container_slots: Option<([i32; 3], usize)>,
    pub ender_open: Option<[i32; 3]>,
    pub station: Option<StationUiSnapshot>,
    pub recipe_ui: RecipeUiSnapshot,
    pub recipe_book_open: [bool; 4],
    pub recipe_book_filtering: [bool; 4],
    pub mount_menu: Option<MountMenuSnapshot>,
    pub sign_edit: Option<SignEditorSnapshot>,
    pub book: Option<BookScreenSnapshot>,
    pub command_block: Option<CommandBlockUiSnapshot>,
    pub gamemode_switcher_selected: Option<i32>,
    pub perspective: u8,
}

#[derive(Default)]
struct ChatJournalState {
    entries: Vec<ChatMessageSnapshot>,
    last_received: u64,
    last_applied: Option<(Vec<ChatMessageSnapshot>, Vec<String>)>,
}

static TELEMETRY_CHAT_HASHES: OnceLock<Mutex<Vec<u64>>> = OnceLock::new();

fn telemetry_chat_hashes() -> &'static Mutex<Vec<u64>> {
    TELEMETRY_CHAT_HASHES.get_or_init(|| Mutex::new(Vec::new()))
}

fn hash_chat_plain(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in text.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub fn mark_telemetry_chat_text(text: &str) {
    let h = hash_chat_plain(text);
    if let Ok(mut hashes) = telemetry_chat_hashes().lock()
        && !hashes.contains(&h)
    {
        if hashes.len() >= 256 {
            hashes.remove(0);
        }
        hashes.push(h);
    }
}

static CLIENT_UI_GENERATION: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static CLIENT_UI_SLOTS: RefCell<(u64, HashMap<String, Arc<ClientUiSnapshot>>)> =
        RefCell::new((0, HashMap::new()));
    static ACTIVE_WORLD_ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static CHAT_JOURNAL: RefCell<ChatJournalState> = RefCell::new(ChatJournalState::default());
}

fn infer_chat_source_and_indicator(component: &serde_json::Value) -> (u8, bool) {
    let key = component.get("translate").and_then(|v| v.as_str());
    match key {
        Some(
            "chat.type.text"
            | "chat.type.announcement"
            | "chat.type.emote"
            | "commands.message.display.incoming",
        ) => (0, false),
        _ => (1, true),
    }
}

pub fn clear_chat_journal() {
    if let Ok(mut hashes) = telemetry_chat_hashes().lock() {
        hashes.clear();
    }
    CHAT_JOURNAL.with(|cell| *cell.borrow_mut() = ChatJournalState::default());
}

pub fn reset_chat_restore_cache() {
    CHAT_JOURNAL.with(|cell| cell.borrow_mut().last_applied = None);
}

pub fn sync_chat_journal(game: &Game<'_>) {
    let received = game.ui.chat.received;
    let empty_now = game.ui.chat.recent_components(1).is_empty();
    let needs_sync = CHAT_JOURNAL.with(|cell| {
        let j = cell.borrow();
        received != j.last_received || (empty_now && !j.entries.is_empty())
    });
    if !needs_sync {
        return;
    }

    let raw_live = game.ui.chat.recent_components(100);
    let now_ticks = game.visual_ticks();
    let ignored_hashes: Vec<u64> = telemetry_chat_hashes()
        .lock()
        .map(|v| v.clone())
        .unwrap_or_default();
    CHAT_JOURNAL.with(|cell| {
        let mut j = cell.borrow_mut();
        let live: Vec<serde_json::Value> = raw_live
            .into_iter()
            .rev()
            .filter(|comp| {
                if ignored_hashes.is_empty() {
                    return true;
                }
                let plain = Text::from(comp.clone()).plain();
                let h = hash_chat_plain(&plain);
                !ignored_hashes.contains(&h)
            })
            .collect();
        if live.is_empty() {
            j.entries.clear();
            j.last_received = received;
            return;
        }
        let mut matched_entries = Vec::with_capacity(live.len());
        let old_len = j.entries.len();
        let mut matched_len = 0usize;
        for drop_old in 0..=old_len {
            let keep = old_len - drop_old;
            if keep <= live.len()
                && j.entries[drop_old..]
                    .iter()
                    .enumerate()
                    .all(|(i, prev)| prev.component == live[i])
            {
                matched_entries.extend(j.entries[drop_old..].iter().cloned());
                matched_len = keep;
                break;
            }
        }
        for comp in &live[matched_len..] {
            let (source, has_indicator) = infer_chat_source_and_indicator(comp);
            matched_entries.push(ChatMessageSnapshot {
                component: comp.clone(),
                source,
                has_indicator,
                added_tick: now_ticks,
            });
        }
        j.entries = matched_entries;
        j.last_received = received;
    });
}

pub fn apply_chat_history_from_snapshot(
    game: &mut Game<'_>,
    ui: &ClientUiSnapshot,
    force: bool,
) {
    if !ui.has_chat_log {
        return;
    }
    let same = CHAT_JOURNAL.with(|cell| {
        let j = cell.borrow();
        let matches_state = j.entries == ui.chat_log
            && j.last_received == game.ui.chat.received
            && game.ui.chat.recent == ui.chat_sent_recent
            && j.last_applied
                .as_ref()
                .is_some_and(|(l, r)| l == &ui.chat_log && r == &ui.chat_sent_recent);
        if force {
            matches_state
        } else {
            j.last_applied
                .as_ref()
                .is_some_and(|(l, r)| l == &ui.chat_log && r == &ui.chat_sent_recent)
        }
    });
    if same {
        return;
    }

    let prev_log = game.ui.chat.log;
    game.ui.chat.log = false;
    game.ui.chat.clear();
    let mut plain_lines = Vec::with_capacity(ui.chat_log.len());
    for entry in &ui.chat_log {
        let source = match entry.source {
            0 => ChatSource::Player,
            2 => ChatSource::Client,
            _ => ChatSource::Server,
        };
        let indicator = entry.has_indicator.then_some(chat::SYSTEM_INDICATOR);
        let text = Text::from(entry.component.clone());
        plain_lines.push(text.plain());
        game.ui.chat.add(
            &game.gui.atlas,
            text,
            indicator,
            source,
            entry.added_tick,
            false,
        );
    }
    game.ui.chat.log = prev_log;
    game.ui.chat.recent = ui.chat_sent_recent.clone();
    game.rreturn_set_remote_chat_lines(&plain_lines);

    let received = game.ui.chat.received;
    CHAT_JOURNAL.with(|cell| {
        let mut j = cell.borrow_mut();
        j.entries = ui.chat_log.clone();
        j.last_received = received;
        j.last_applied = Some((ui.chat_log.clone(), ui.chat_sent_recent.clone()));
    });
}

pub fn set_active_ui_world_root(world_root: &Path) {
    if world_root.as_os_str().is_empty() {
        return;
    }
    ACTIVE_WORLD_ROOT.with(|c| {
        *c.borrow_mut() = Some(world_root.to_path_buf());
    });
}

pub fn clear_active_ui_world_root() {
    ACTIVE_WORLD_ROOT.with(|c| {
        *c.borrow_mut() = None;
    });
}

pub fn resolve_ui_world_root(game_world_root: &Path) -> PathBuf {
    if !game_world_root.as_os_str().is_empty() {
        return game_world_root.to_path_buf();
    }
    ACTIVE_WORLD_ROOT.with(|c| c.borrow().clone().unwrap_or_default())
}

static UI_MODE_GUARD_TICKS: AtomicUsize = AtomicUsize::new(0);

pub fn arm_ui_mode_guard(ticks: usize) {
    let cur = UI_MODE_GUARD_TICKS.load(Ordering::Acquire);
    if ticks > cur {
        UI_MODE_GUARD_TICKS.store(ticks, Ordering::Release);
    }
}

pub fn tick_ui_mode_guard() {
    let cur = UI_MODE_GUARD_TICKS.load(Ordering::Acquire);
    if cur > 0 {
        UI_MODE_GUARD_TICKS.store(cur - 1, Ordering::Release);
    }
}

pub fn should_suppress_mode_inventory_reset() -> bool {
    UI_MODE_GUARD_TICKS.load(Ordering::Acquire) > 0 || is_scrubbing()
}

pub fn close_client_container_local(game: &mut Game<'_>) {
    game.pad_clear_focus();
    game.mod_browser_closed();
    game.reset_inventory_clicks();
    game.rreturn_close_station_local_only();
    game.mount_closed();
    game.recipe_ui.reset_screen();
    if game.remote.is_some() {
        game.rreturn_remote_close_local_only();
    } else {
        game.carried = None;
        game.craft_grid.fill(None);
    }
    game.container = None;
    game.open_container_slots = None;
    game.ender_open = None;
    game.craft_table = None;
    game.craft_size = 2;
}

pub fn clear_client_ui_slots() {
    CLIENT_UI_GENERATION.fetch_add(1, Ordering::Release);
    CLIENT_UI_SLOTS.with(|c| {
        let mut cell = c.borrow_mut();
        cell.0 = CLIENT_UI_GENERATION.load(Ordering::Acquire);
        cell.1.clear();
    });
    if let Ok(mut guard) = pending_preopened_ui_lock().lock() {
        *guard = None;
    }
}

pub fn get_cached_client_ui_slot(slot: &str) -> Option<Arc<ClientUiSnapshot>> {
    let epoch_gen = CLIENT_UI_GENERATION.load(Ordering::Acquire);
    CLIENT_UI_SLOTS.with(|c| {
        let mut cell = c.borrow_mut();
        if cell.0 != epoch_gen {
            cell.0 = epoch_gen;
            cell.1.clear();
            return None;
        }
        cell.1.get(slot).map(Arc::clone)
    })
}

pub fn cache_client_ui_slot(slot: &str, snap: Arc<ClientUiSnapshot>) {
    let epoch_gen = CLIENT_UI_GENERATION.load(Ordering::Acquire);
    CLIENT_UI_SLOTS.with(|c| {
        let mut cell = c.borrow_mut();
        if cell.0 != epoch_gen {
            cell.0 = epoch_gen;
            cell.1.clear();
        }
        cell.1.insert(slot.to_owned(), snap);
    });
}

pub fn client_screen_id(screen: Screen) -> &'static str {
    UiScreenKind::from_screen(screen).as_str()
}

const POST_LOAD_SETTLE_TICKS: u32 = 3;

thread_local! {
    static CLIENT_POST_LOAD_SETTLE: Cell<u32> = const { Cell::new(0) };
}

pub fn reset_client_load_settle() {
    CLIENT_POST_LOAD_SETTLE.with(|c| c.set(0));
}

pub fn update_client_load_settle(game: &Game<'_>) {
    if game.title.is_some() || game.rreturn_is_world_loading() {
        reset_client_load_settle();
        return;
    }
    CLIENT_POST_LOAD_SETTLE.with(|c| {
        let cur = c.get();
        if cur == 0 && !game.rreturn_remote_backlog_empty() {
            return;
        }
        if cur < POST_LOAD_SETTLE_TICKS {
            c.set(cur + 1);
        }
    });
}

pub fn is_client_post_load_settling(game: &Game<'_>) -> bool {
    game.rreturn_is_world_loading()
        || CLIENT_POST_LOAD_SETTLE.with(|c| c.get() < POST_LOAD_SETTLE_TICKS)
}

pub fn is_scrub_initial_sync_pending(game: &Game<'_>) -> bool {
    with_scrub_ring(|r| r.frames.is_empty() || r.last_dim != Some(game.dim))
        && !game.rreturn_remote_backlog_empty()
}

pub fn is_scrub_recordable_client(game: &Game<'_>) -> bool {
    game.title.is_none()
        && game.player.is_some()
        && !game.pauses_game()
        && game.screen != Screen::Dead
        && !game.rreturn_is_world_loading()
        && !is_client_post_load_settling(game)
        && !is_scrub_initial_sync_pending(game)
}

pub fn is_text_input_focused(game: &Game<'_>) -> bool {
    if game.sign_edit.is_some() || game.rreturn_is_book_editing() {
        return true;
    }
    match game.screen {
        Screen::Chat | Screen::CommandBlock | Screen::Social => true,
        Screen::Creative => {
            game.creative_screen
                .tabs
                .get(game.creative_screen.selected)
                .is_some_and(|t| t.search)
                || game.mod_browser_typing()
        }
        Screen::Inventory => {
            game.recipe_search_focused() || game.station_typing() || game.mod_browser_typing()
        }
        Screen::Options | Screen::WorldOptions | Screen::DebugOptions | Screen::BlockEditor => true,
        _ => false,
    }
}

pub fn capture_client_ui_snapshot(game: &Game<'_>) -> ClientUiSnapshot {
    sync_chat_journal(game);
    let chat_log = CHAT_JOURNAL.with(|cell| cell.borrow().entries.clone());
    let chat_sent_recent = game.ui.chat.recent.clone();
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
        ender_open: game.ender_open.map(|p| [p.0, p.1, p.2]),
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

fn ui_slot_file(world_root: &Path, slot: &str) -> PathBuf {
    slot_dir(world_root, slot).join("ui.rrsn")
}

pub fn save_client_ui_slot(world_root: &Path, slot: &str, snap: ClientUiSnapshot) {
    let resolved = resolve_ui_world_root(world_root);
    let arc = Arc::new(snap);
    if !resolved.as_os_str().is_empty() {
        let disk = DiskUiSnapshot::from_live(&arc);
        enqueue_ui_disk_persist(ui_slot_file(&resolved, slot), disk);
    }
    cache_client_ui_slot(slot, arc);
}

pub fn load_disk_client_ui_slot_only(
    world_root: &Path,
    slot: &str,
) -> Option<Arc<ClientUiSnapshot>> {
    if world_root.as_os_str().is_empty() {
        return None;
    }
    flush_background_disk_worker_only();
    let disk: DiskUiSnapshot = read_rrui_file(&ui_slot_file(world_root, slot))?;
    Some(Arc::new(disk.to_live()))
}

pub fn load_client_ui_slot(world_root: &Path, slot: &str) -> Option<Arc<ClientUiSnapshot>> {
    if let Some(cached) = get_cached_client_ui_slot(slot) {
        return Some(cached);
    }
    let resolved = resolve_ui_world_root(world_root);
    let parsed = load_disk_client_ui_slot_only(&resolved, slot)?;
    cache_client_ui_slot(slot, Arc::clone(&parsed));
    Some(parsed)
}

fn ui_find_local_guest(srv: &Game<'_>) -> Option<(usize, u32)> {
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

fn has_server_menu_ui(ui: &ClientUiSnapshot) -> bool {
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

fn reopen_guest_container_on_server_opts(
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
    apply_chat_history_from_snapshot(game, ui, !is_scrub_preview);
    game.ui.chat_draft = ui.chat_draft.as_ref().map(|(text, command)| ChatDraft {
        text: text.clone(),
        command: *command,
    });
    game.ui.chat_draft_shown = ui.chat_draft_shown;
    game.ui.in_bed_chat = ui.in_bed_chat;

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
    game.rreturn_set_camera_type(ui.perspective);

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
                    game.ender_open = ui.ender_open.map(|p| (p[0], p[1], p[2]));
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
                    .unwrap_or([game.cursor.0, game.cursor.1]);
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

type PendingPreopenedUi = (u64, String, (Option<Arc<ClientUiSnapshot>>, Option<i32>));

static PENDING_PREOPENED_UI: OnceLock<Mutex<Option<PendingPreopenedUi>>> = OnceLock::new();

fn pending_preopened_ui_lock() -> &'static Mutex<Option<PendingPreopenedUi>> {
    PENDING_PREOPENED_UI.get_or_init(|| Mutex::new(None))
}

pub fn store_pending_preopened_ui(
    epoch: u64,
    slot: String,
    preopened: (Option<Arc<ClientUiSnapshot>>, Option<i32>),
) {
    if let Ok(mut guard) = pending_preopened_ui_lock().lock() {
        *guard = Some((epoch, slot, preopened));
    }
}

pub fn take_pending_preopened_ui(
    epoch: u64,
    slot: &str,
) -> Option<(Option<Arc<ClientUiSnapshot>>, Option<i32>)> {
    if let Ok(mut guard) = pending_preopened_ui_lock().lock()
        && let Some((stored_epoch, ref stored_slot, _)) = *guard
        && stored_epoch == epoch
        && stored_slot == slot
    {
        guard.take().map(|(_, _, pre)| pre)
    } else {
        None
    }
}

pub fn preopen_client_ui_on_server(
    srv: &mut Game<'_>,
    slot: &str,
    preloaded_ui: Option<Arc<ClientUiSnapshot>>,
    policy: &RollbackPolicy,
) -> (Option<Arc<ClientUiSnapshot>>, Option<i32>) {
    let ui_arc = preloaded_ui.or_else(|| {
        (slot != "scrub")
            .then(|| load_disk_client_ui_slot_only(&srv.world_root, slot))
            .flatten()
    });
    let srv_game_mode = if let Some(ref ui) = ui_arc
        && (has_server_menu_ui(ui) || policy.player_inventory || policy.player_abilities)
    {
        reopen_guest_container_on_server_opts(srv, ui, policy.player_inventory, true)
    } else {
        None
    };
    (ui_arc, srv_game_mode)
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
        let t_poll = std::time::Instant::now();
        let _ = game.poll_remote();
        poll_remote_ns = t_poll.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        srv_game_mode = pre_gm;
    } else {
        let t_poll1 = std::time::Instant::now();
        let _ = game.poll_remote();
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
            srv_game_mode = server
                .call(move |srv| {
                    reopen_guest_container_on_server_opts(srv, &ui_srv, restore_items, false)
                })
                .flatten();
            let t_poll2 = std::time::Instant::now();
            let _ = game.poll_remote();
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
                    game.creative_screen.shown(
                        &game.pack.names,
                        first * 9 + slot - horizon_client::creative::Creative::DISPLAY,
                    )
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
    }
    out
}
