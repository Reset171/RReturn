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
            && game.ui.chat.recent.iter().eq(ui.chat_sent_recent.iter())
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
    game.ui.chat.recent = ui.chat_sent_recent.iter().cloned().collect();
    game.rreturn_set_remote_chat_lines(&plain_lines);

    let received = game.ui.chat.received;
    CHAT_JOURNAL.with(|cell| {
        let mut j = cell.borrow_mut();
        j.entries = ui.chat_log.clone();
        j.last_received = received;
        j.last_applied = Some((ui.chat_log.clone(), ui.chat_sent_recent.clone()));
    });
}


pub fn snapshot_chat_journal_entries() -> Vec<ChatMessageSnapshot> {
    CHAT_JOURNAL.with(|cell| cell.borrow().entries.clone())
}
