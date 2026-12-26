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
use super::disk_persist::{
    flush_background_disk_worker_only, flush_ui_disk_persist_for_path,
    is_commit_persist_in_flight,
};
use super::storage::ensure_commit_tree_ready;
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
    DemoIntro,
}

impl UiScreenKind {
    pub fn from_screen(screen: Screen) -> Self {
        match screen {
            Screen::Playing => Self::Playing,
            Screen::GameModeSwitcher => Self::GameModeSwitcher,
            Screen::Overlay("emote_wheel") => Self::EmoteWheel,
            Screen::Overlay(_) => Self::Mod,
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
            Screen::DemoIntro => Self::DemoIntro,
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
            Self::DemoIntro => "demo_intro",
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

static PENDING_OWNER_ROLLBACK_FENCE: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static CLIENT_ASYNC_SYNC_PENDING: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static SERVER_ASYNC_ROLLBACK_IN_PROGRESS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static SHARED_DISK_UI_SLOTS: OnceLock<Mutex<HashMap<String, Option<Arc<DiskUiSnapshot>>>>> =
    OnceLock::new();

pub struct ServerAsyncRollbackGuard;

impl ServerAsyncRollbackGuard {
    pub fn enter() -> Self {
        SERVER_ASYNC_ROLLBACK_IN_PROGRESS.store(true, Ordering::Release);
        Self
    }
}

impl Drop for ServerAsyncRollbackGuard {
    fn drop(&mut self) {
        SERVER_ASYNC_ROLLBACK_IN_PROGRESS.store(false, Ordering::Release);
    }
}

pub fn is_server_async_rollback_in_progress() -> bool {
    SERVER_ASYNC_ROLLBACK_IN_PROGRESS.load(Ordering::Acquire)
}

pub fn clear_server_async_rollback_in_progress() {
    SERVER_ASYNC_ROLLBACK_IN_PROGRESS.store(false, Ordering::Release);
}

fn shared_disk_ui_slots_lock() -> &'static Mutex<HashMap<String, Option<Arc<DiskUiSnapshot>>>> {
    SHARED_DISK_UI_SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn cache_shared_disk_ui_slot(slot: &str, snap: Option<Arc<DiskUiSnapshot>>) {
    if slot.is_empty() || slot == "scrub" {
        return;
    }
    if let Ok(mut map) = shared_disk_ui_slots_lock().lock() {
        if map.len() >= 64 && !map.contains_key(slot) {
            map.clear();
        }
        map.insert(slot.to_owned(), snap);
    }
}

pub fn get_shared_disk_ui_slot(slot: &str) -> Option<Option<Arc<DiskUiSnapshot>>> {
    shared_disk_ui_slots_lock()
        .lock()
        .ok()
        .and_then(|map| map.get(slot).cloned())
}

pub fn set_client_async_sync_pending(epoch: u64) {
    CLIENT_ASYNC_SYNC_PENDING.store(epoch, Ordering::Release);
}

pub fn has_client_async_sync_pending() -> bool {
    CLIENT_ASYNC_SYNC_PENDING.load(Ordering::Acquire) != 0
}

pub fn clear_client_async_sync_pending() {
    CLIENT_ASYNC_SYNC_PENDING.store(0, Ordering::Release);
}

pub fn set_pending_owner_rollback_fence(nonce: u64) {
    PENDING_OWNER_ROLLBACK_FENCE.store(nonce, Ordering::Release);
}

pub fn queue_owner_rollback_fence_on_server(srv: &Game<'_>) {
    let nonce = next_remote_fence_nonce();
    if send_owner_remote_fence(srv, nonce) {
        PENDING_OWNER_ROLLBACK_FENCE.store(nonce, Ordering::Release);
    } else {
        PENDING_OWNER_ROLLBACK_FENCE.store(0, Ordering::Release);
    }
}

pub fn take_owner_rollback_fence() -> Option<u64> {
    let nonce = PENDING_OWNER_ROLLBACK_FENCE.swap(0, Ordering::AcqRel);
    (nonce != 0).then_some(nonce)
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
    CLIENT_ASYNC_SYNC_PENDING.store(0, Ordering::Release);
    PENDING_OWNER_ROLLBACK_FENCE.store(0, Ordering::Release);
    CLIENT_UI_SLOTS.with(|c| {
        let mut cell = c.borrow_mut();
        cell.0 = CLIENT_UI_GENERATION.load(Ordering::Acquire);
        cell.1.clear();
    });
    if let Ok(mut map) = shared_disk_ui_slots_lock().lock() {
        map.clear();
    }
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
    cache_shared_disk_ui_slot(slot, Some(Arc::new(DiskUiSnapshot::from_live(&snap))));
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


pub fn ui_slot_file(world_root: &Path, slot: &str) -> PathBuf {
    let cid = rr_vcs::resolve_commit_id(world_root, slot.trim())
        .unwrap_or_else(|_| slot.trim().to_owned());
    rr_vcs::commit_dir(world_root, &cid).join("ui.rrsn")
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
    let cid = rr_vcs::resolve_commit_id(world_root, slot.trim())
        .unwrap_or_else(|_| slot.trim().to_owned());
    let sidecar = rr_vcs::commit_dir(world_root, &cid).join("ui.rrsn");
    flush_ui_disk_persist_for_path(&sidecar);
    if let Some(disk) = read_rrui_file::<DiskUiSnapshot>(&sidecar) {
        return Some(Arc::new(disk.to_live()));
    }
    if is_commit_persist_in_flight(&cid) {
        flush_background_disk_worker_only();
    }
    if ensure_commit_tree_ready(world_root, &cid) {
        let tree_ui = rr_vcs::commit_tree_dir(world_root, &cid).join("ui.rrsn");
        if let Some(disk) = read_rrui_file::<DiskUiSnapshot>(&tree_ui) {
            return Some(Arc::new(disk.to_live()));
        }
    }
    None
}

pub fn load_client_ui_slot(world_root: &Path, slot: &str) -> Option<Arc<ClientUiSnapshot>> {
    if let Some(cached) = get_cached_client_ui_slot(slot) {
        return Some(cached);
    }
    if let Some(shared) = get_shared_disk_ui_slot(slot) {
        let arc = Arc::new((*shared?).clone().to_live());
        cache_client_ui_slot(slot, Arc::clone(&arc));
        return Some(arc);
    }
    let resolved = resolve_ui_world_root(world_root);
    let parsed = load_disk_client_ui_slot_only(&resolved, slot)?;
    cache_client_ui_slot(slot, Arc::clone(&parsed));
    Some(parsed)
}


type PendingPreopenedUi = (u64, String, (Option<Arc<ClientUiSnapshot>>, Option<i32>));

static PENDING_PREOPENED_UI: OnceLock<Mutex<Option<PendingPreopenedUi>>> = OnceLock::new();

pub fn pending_preopened_ui_lock() -> &'static Mutex<Option<PendingPreopenedUi>> {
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
