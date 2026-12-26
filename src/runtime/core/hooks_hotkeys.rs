use super::super::{Dim, Game};
use super::api_bridge::{ApiRollbackCtxGuard, ApiSaveReasonGuard, current_client_policy_hint};
use super::capture_timeline::create_commit_on_server_opts;
use super::disk_persist::{dispatch_pending_disk_persists, record_client_commit_cursor};
use super::disk_schema_entities::DiskUiSnapshot;
use super::policy::{has_cheat_permission, has_level_4_permission};
use super::restore::rollback_checkpoint_on_server;
use super::restore_client::apply_client_rollback_with_ui_preopened;
use super::scrub_playback::is_scrubbing;
use super::snapshots::{client_epoch_needs_sync, get_rollback_epoch};
use super::status_hud::{
    clear_status_hud, status_hud_begin, status_hud_finish, status_hud_finish_or_record,
    StatusOpKind,
};
use super::telemetry::mod_chat;
use super::types::{tr, tr_args, with_state, with_state_mut, EndToEndBenchmark};
use super::ui_snapshot::{
    cache_client_ui_slot, clear_client_async_sync_pending, close_client_container_local,
    has_client_async_sync_pending, is_server_async_rollback_in_progress,
    set_active_ui_world_root, take_pending_preopened_ui, ClientUiSnapshot,
    ServerAsyncRollbackGuard,
};
use super::ui_snapshot_menus::capture_client_ui_snapshot;
use super::ui_snapshot_restore::publish_async_server_rollback_for_owner;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::Instant;

enum AsyncHotkeyEvent {
    SaveDone {
        req_id: u64,
        cid: Option<String>,
        root: PathBuf,
        text: String,
        server_ns: u64,
        ipc_call_ns: u64,
    },
    LoadFailed(String),
}

struct AsyncHotkeyLoadMeta {
    epoch: u64,
    root: PathBuf,
    text: String,
    skip_client_ui: bool,
    silent_chat: bool,
    server_ns: u64,
    started_at: Instant,
}

struct AtomicFlagResetGuard(&'static AtomicBool);

impl Drop for AtomicFlagResetGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

static ASYNC_SAVE_REQ_SEQ: AtomicU64 = AtomicU64::new(1);
static ASYNC_SAVE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static ASYNC_LOAD_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static ASYNC_HOTKEY_EVENT_READY: AtomicBool = AtomicBool::new(false);
static ASYNC_HOTKEY_EVENTS: OnceLock<Mutex<VecDeque<AsyncHotkeyEvent>>> = OnceLock::new();
static ASYNC_HOTKEY_LOAD_META: OnceLock<Mutex<Option<AsyncHotkeyLoadMeta>>> = OnceLock::new();

type PendingAsyncSaveLocal = (Dim, ((u64, u64), u64), Arc<ClientUiSnapshot>, Instant);

thread_local! {
    static PENDING_ASYNC_SAVE_LOCAL: RefCell<HashMap<u64, PendingAsyncSaveLocal>> =
        RefCell::new(HashMap::new());
    static IN_CLIENT_ROLLBACK_SYNC: Cell<bool> = const { Cell::new(false) };
}

fn async_hotkey_events_lock() -> &'static Mutex<VecDeque<AsyncHotkeyEvent>> {
    ASYNC_HOTKEY_EVENTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn async_hotkey_load_meta_lock() -> &'static Mutex<Option<AsyncHotkeyLoadMeta>> {
    ASYNC_HOTKEY_LOAD_META.get_or_init(|| Mutex::new(None))
}

fn push_async_hotkey_event(ev: AsyncHotkeyEvent) {
    if let Ok(mut q) = async_hotkey_events_lock().lock() {
        q.push_back(ev);
        ASYNC_HOTKEY_EVENT_READY.store(true, Ordering::Release);
    }
}

fn store_async_hotkey_load_meta(meta: AsyncHotkeyLoadMeta) {
    if let Ok(mut g) = async_hotkey_load_meta_lock().lock() {
        *g = Some(meta);
    }
}

fn take_async_hotkey_load_meta(epoch: u64) -> Option<AsyncHotkeyLoadMeta> {
    async_hotkey_load_meta_lock().lock().ok().and_then(|mut g| {
        if g.as_ref().is_some_and(|m| m.epoch == epoch) {
            g.take()
        } else {
            None
        }
    })
}

pub fn clear_async_hotkey_state() {
    ASYNC_SAVE_IN_FLIGHT.store(false, Ordering::Release);
    ASYNC_LOAD_IN_FLIGHT.store(false, Ordering::Release);
    ASYNC_HOTKEY_EVENT_READY.store(false, Ordering::Release);
    if let Ok(mut q) = async_hotkey_events_lock().lock() {
        q.clear();
    }
    if let Ok(mut g) = async_hotkey_load_meta_lock().lock() {
        *g = None;
    }
    PENDING_ASYNC_SAVE_LOCAL.with(|c| c.borrow_mut().clear());
    clear_status_hud();
}

pub fn poll_async_hotkey_events(game: &mut Game<'_>) {
    if game.remote.is_none() {
        return;
    }
    if !ASYNC_HOTKEY_EVENT_READY.swap(false, Ordering::AcqRel) {
        return;
    }
    let batch: Vec<AsyncHotkeyEvent> = async_hotkey_events_lock()
        .lock()
        .map(|mut q| q.drain(..).collect())
        .unwrap_or_default();
    for ev in batch {
        match ev {
            AsyncHotkeyEvent::SaveDone {
                req_id,
                cid,
                root,
                text,
                server_ns,
                ipc_call_ns,
            } => {
                let local = PENDING_ASYNC_SAVE_LOCAL.with(|c| c.borrow_mut().remove(&req_id));
                set_active_ui_world_root(&root);
                if let Some(cid) = cid {
                    let t_ui = Instant::now();
                    let (ui_ns, total_ns) = if let Some((dim, pre_cursor, ui_snap, t_e2e)) = local {
                        record_client_commit_cursor(&cid, dim, pre_cursor);
                        cache_client_ui_slot(&cid, ui_snap);
                        let ui_ns = t_ui.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                        let total_ns = t_e2e.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                        (ui_ns, total_ns)
                    } else {
                        (0, ipc_call_ns)
                    };
                    with_state_mut(|st| {
                        if let Some(ref mut sb) = st.last_save_benchmark {
                            sb.client_ui_ns = ui_ns;
                        }
                        st.last_save_e2e_benchmark = Some(EndToEndBenchmark {
                            total_ns,
                            ipc_call_ns,
                            server_ns,
                            client_ns: ui_ns,
                            total_ms: total_ns as f64 / 1_000_000.0,
                        });
                    });
                    status_hud_finish(true);
                } else {
                    status_hud_finish(false);
                }
                mod_chat(game, &text);
            }
            AsyncHotkeyEvent::LoadFailed(text) => {
                status_hud_finish(false);
                mod_chat(game, &text);
            }
        }
    }
}

pub fn execute_checkpoint_save_hotkey(game: &mut Game<'_>) {
    let t_e2e = Instant::now();
    let pre_cursor = (
        game.world.chunks.touch_cursor(),
        game.world.chunks.membership_revision(),
    );
    let dim = game.dim;
    let ui_snap = Arc::new(capture_client_ui_snapshot(game));
    let ui_disk = DiskUiSnapshot::from_live(&ui_snap);
    if let Some(server) = &game.integrated {
        if ASYNC_SAVE_IN_FLIGHT.swap(true, Ordering::AcqRel) {
            return;
        }
        status_hud_begin(StatusOpKind::Save);
        let req_id = ASYNC_SAVE_REQ_SEQ.fetch_add(1, Ordering::Relaxed);
        PENDING_ASYNC_SAVE_LOCAL.with(|c| {
            let mut map = c.borrow_mut();
            if map.len() > 8 {
                map.clear();
            }
            map.insert(req_id, (dim, pre_cursor, ui_snap, t_e2e));
        });
        server.post(move |srv| {
            let _flag = AtomicFlagResetGuard(&ASYNC_SAVE_IN_FLIGHT);
            let root = srv.world_root.clone();
            if !has_cheat_permission(srv, None) {
                push_async_hotkey_event(AsyncHotkeyEvent::SaveDone {
                    req_id,
                    cid: None,
                    root,
                    text: tr("command.rreturn.no_permission"),
                    server_ns: 0,
                    ipc_call_ns: t_e2e.elapsed().as_nanos().min(u64::MAX as u128) as u64,
                });
                return;
            }
            let _save_guard = ApiSaveReasonGuard::push(rr_api::SaveReason::Hotkey);
            let cid = create_commit_on_server_opts(
                srv,
                None,
                None,
                rr_vcs::CommitKind::Hotkey,
                "",
                true,
                Some(ui_disk),
            );
            let text = if cid.is_some() {
                dispatch_pending_disk_persists(srv);
                tr("command.rreturn.set.success")
            } else {
                tr("command.rreturn.set.failed")
            };
            let server_ns = with_state(|st| {
                st.last_save_benchmark
                    .as_ref()
                    .map(|b| b.total_ns)
                    .unwrap_or(0)
            });
            let ipc_call_ns = t_e2e.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            push_async_hotkey_event(AsyncHotkeyEvent::SaveDone {
                req_id,
                cid,
                root,
                text,
                server_ns,
                ipc_call_ns,
            });
        });
    } else if !has_cheat_permission(game, None) {
        mod_chat(game, &tr("command.rreturn.no_permission"));
    } else {
        status_hud_begin(StatusOpKind::Save);
        with_state_mut(|st| st.pending_save_request = true);
    }
}

pub fn execute_checkpoint_rollback_hotkey(game: &mut Game<'_>) {
    let t_e2e = Instant::now();
    if let Some(server) = &game.integrated {
        if ASYNC_LOAD_IN_FLIGHT.swap(true, Ordering::AcqRel) {
            return;
        }
        status_hud_begin(StatusOpKind::Rollback);
        server.post(move |srv| {
            let _flag = AtomicFlagResetGuard(&ASYNC_LOAD_IN_FLIGHT);
            let _async_guard = ServerAsyncRollbackGuard::enter();
            let root = srv.world_root.clone();
            if !has_level_4_permission(srv, None) {
                push_async_hotkey_event(AsyncHotkeyEvent::LoadFailed(tr(
                    "command.rreturn.no_permission",
                )));
                return;
            }
            let _rb_guard =
                ApiRollbackCtxGuard::push(rr_api::RollbackReason::HotkeyLoad, None);
            if rollback_checkpoint_on_server(srv) {
                let epoch = get_rollback_epoch();
                let actual_cid = with_state(|st| st.head_commit.clone()).unwrap_or_default();
                let hint = current_client_policy_hint(srv, false);
                let server_ns = with_state(|st| {
                    st.last_benchmark
                        .as_ref()
                        .map(|b| b.total_ns)
                        .unwrap_or(0)
                });
                let text = tr_args(
                    "command.rreturn.load.success",
                    &[&srv.world.game_time.to_string()],
                );
                store_async_hotkey_load_meta(AsyncHotkeyLoadMeta {
                    epoch,
                    root,
                    text,
                    skip_client_ui: hint.skip_client_ui,
                    silent_chat: hint.silent_chat,
                    server_ns,
                    started_at: t_e2e,
                });
                publish_async_server_rollback_for_owner(
                    srv,
                    epoch,
                    actual_cid,
                    hint.skip_client_ui,
                );
            } else {
                push_async_hotkey_event(AsyncHotkeyEvent::LoadFailed(tr(
                    "command.rreturn.load.failed",
                )));
            }
        });
    } else if !has_level_4_permission(game, None) {
        mod_chat(game, &tr("command.rreturn.no_permission"));
    } else {
        status_hud_begin(StatusOpKind::Rollback);
        close_client_container_local(game);
        game.screen = super::super::Screen::Playing;
        with_state_mut(|st| st.pending_load_request = true);
    }
}

pub fn sync_client_after_server_rollback_if_needed(game: &mut Game<'_>) {
    if game.remote.is_none()
        || IN_CLIENT_ROLLBACK_SYNC.with(|c| c.get())
        || is_server_async_rollback_in_progress()
    {
        return;
    }
    if !client_epoch_needs_sync() || get_rollback_epoch() == 0 {
        return;
    }
    clear_client_async_sync_pending();
    IN_CLIENT_ROLLBACK_SYNC.with(|c| c.set(true));
    let epoch = get_rollback_epoch();
    let cid = with_state(|st| st.head_commit.clone().unwrap_or_else(|| st.current_slot.clone()));
    let preopened = take_pending_preopened_ui(epoch, &cid);
    let load_meta = take_async_hotkey_load_meta(epoch);
    let t_cli = Instant::now();
    close_client_container_local(game);
    if game.screen == super::super::Screen::Dead {
        game.ui.death_time = 0;
        game.ui.died_at = None;
        game.ui.death_confirm = None;
    }
    game.screen = super::super::Screen::Playing;
    let (restore_ui, emit_log) = match &load_meta {
        Some(m) => (!m.skip_client_ui, !m.silent_chat),
        None => (true, true),
    };
    apply_client_rollback_with_ui_preopened(game, &cid, restore_ui, emit_log, preopened);
    let client_ms = t_cli.elapsed().as_secs_f64() * 1000.0;
    if let Some(meta) = load_meta {
        set_active_ui_world_root(&meta.root);
        let client_ns = t_cli.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        let total_ns = meta.started_at.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        let ipc_call_ns = total_ns.saturating_sub(client_ns);
        with_state_mut(|st| {
            st.last_load_e2e_benchmark = Some(EndToEndBenchmark {
                total_ns,
                ipc_call_ns,
                server_ns: meta.server_ns,
                client_ns,
                total_ms: total_ns as f64 / 1_000_000.0,
            });
        });
        status_hud_finish_or_record(StatusOpKind::Rollback, true, total_ns as f64 / 1_000_000.0);
        mod_chat(game, &meta.text);
    } else {
        status_hud_finish_or_record(StatusOpKind::Rollback, true, client_ms);
    }
    IN_CLIENT_ROLLBACK_SYNC.with(|c| c.set(false));
}

pub fn handle_poll_remote_pre(game: &mut Game<'_>) -> bool {
    if is_scrubbing() {
        return true;
    }
    if ASYNC_HOTKEY_EVENT_READY.load(Ordering::Acquire) {
        poll_async_hotkey_events(game);
    }
    if is_server_async_rollback_in_progress() {
        return true;
    }
    if has_client_async_sync_pending() && !IN_CLIENT_ROLLBACK_SYNC.with(|c| c.get()) {
        sync_client_after_server_rollback_if_needed(game);
    }
    false
}
