use super::super::Game;
use super::snapshots::TimelineSnapshot;
use horizon_core::nbt::{Compound, JavaString, Tag};
use rreturn::api as rr_api;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

pub type CustomStateMap = BTreeMap<String, Vec<u8>>;

static SCRUB_CUSTOM_FRAMES: OnceLock<Mutex<BTreeMap<i64, Arc<CustomStateMap>>>> = OnceLock::new();

fn scrub_frames_lock() -> &'static Mutex<BTreeMap<i64, Arc<CustomStateMap>>> {
    SCRUB_CUSTOM_FRAMES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

pub fn api_capture_custom_states(
    game: &Game<'_>,
    slot: &str,
    reason: &rr_api::SaveReason,
    is_scrub: bool,
) -> Option<Arc<CustomStateMap>> {
    if !rr_api::has_state_providers() {
        return None;
    }
    let providers = rr_api::snapshot_state_providers();
    if providers.is_empty() {
        return None;
    }
    let ctx = rr_api::CaptureStateContext {
        slot: slot.to_owned(),
        reason: reason.clone(),
        game_time: game.world.game_time,
        day_time: game.world.day_time,
        active_dim: game.dim.id().to_owned(),
        is_scrub,
    };
    let mut map = BTreeMap::new();
    for p in providers {
        if let Some(bytes) = p.capture(&ctx) {
            map.insert(p.id().to_owned(), bytes);
        }
    }
    if map.is_empty() {
        None
    } else {
        Some(Arc::new(map))
    }
}

pub fn api_restore_custom_states(
    game: &Game<'_>,
    slot: &str,
    reason: &rr_api::RollbackReason,
    snap: &TimelineSnapshot,
    is_scrub: bool,
) {
    if !rr_api::has_state_providers() {
        return;
    }
    let providers = rr_api::snapshot_state_providers();
    if providers.is_empty() {
        return;
    }
    let scrub_map = if is_scrub {
        api_get_scrub_custom_frame(snap.game_time)
    } else {
        None
    };
    let map_ref: Option<&CustomStateMap> = snap
        .custom_states
        .as_deref()
        .or(scrub_map.as_deref());
    let ctx = rr_api::RestoreStateContext {
        slot: slot.to_owned(),
        reason: reason.clone(),
        target_game_time: snap.game_time,
        active_dim: game.dim.id().to_owned(),
        is_scrub,
    };
    for p in providers {
        let payload = map_ref.and_then(|m| m.get(p.id()).map(Vec::as_slice));
        p.restore(&ctx, payload);
    }
}

pub fn api_record_scrub_custom_tick(tick: i64) {
    if !rr_api::has_state_providers() {
        return;
    }
    let providers = rr_api::snapshot_state_providers();
    let mut map = BTreeMap::new();
    for p in providers {
        if let Some(bytes) = p.capture_scrub_tick(tick) {
            map.insert(p.id().to_owned(), bytes);
        }
    }
    if map.is_empty() {
        return;
    }
    if let Ok(mut frames) = scrub_frames_lock().lock() {
        frames.insert(tick, Arc::new(map));
        while frames.len() > 24_000 {
            if let Some(&oldest) = frames.keys().next() {
                frames.remove(&oldest);
            } else {
                break;
            }
        }
    }
}

pub fn api_preview_scrub_custom_tick(tick: i64) {
    if !rr_api::has_state_providers() {
        return;
    }
    let map = api_get_scrub_custom_frame(tick);
    let providers = rr_api::snapshot_state_providers();
    for p in providers {
        let payload = map.as_ref().and_then(|m| m.get(p.id()).map(Vec::as_slice));
        p.preview_scrub_tick(tick, payload);
    }
}

pub fn api_get_scrub_custom_frame(tick: i64) -> Option<Arc<CustomStateMap>> {
    let frames = scrub_frames_lock().lock().ok()?;
    frames
        .get(&tick)
        .cloned()
        .or_else(|| frames.range(..=tick).next_back().map(|(_, v)| Arc::clone(v)))
}

pub fn api_truncate_scrub_custom_after(max_tick: i64) {
    if !rr_api::has_state_providers() {
        return;
    }
    if let Ok(mut frames) = scrub_frames_lock().lock() {
        frames.retain(|&t, _| t <= max_tick);
    }
}

pub fn api_clear_scrub_custom() {
    if let Ok(mut frames) = scrub_frames_lock().lock() {
        frames.clear();
    }
}

pub fn encode_custom_states_tag(states: &CustomStateMap) -> Tag {
    let mut map = Compound::new();
    for (k, v) in states {
        map.insert(JavaString::from(k.as_str()), Tag::ByteArray(v.clone()));
    }
    Tag::Compound(map)
}

pub fn decode_custom_states_tag(tag: Option<&Tag>) -> Option<Arc<CustomStateMap>> {
    let Tag::Compound(c) = tag? else {
        return None;
    };
    let mut out = BTreeMap::new();
    for (k, v) in c {
        if let Tag::ByteArray(bytes) = v {
            out.insert(k.to_string_lossy(), bytes.clone());
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(Arc::new(out))
    }
}
