use super::super::{Dim, Game};
use super::capture::{promote_world_block_entity_tickers, snapshot_stopwatches_elapsed};
use super::det_rng::*;
use super::rrtl::*;
use super::scrub::is_scrubbing;
use super::scrub_disk_store::{
    SCRUB_DISK_INDEX_REV, SCRUB_DISK_SERVER_MIN_TICK, SCRUB_DISK_WORLD_GEN,
    scrub_disk_get_server_chain, scrub_disk_has_server_unloaded, scrub_disk_is_open,
    scrub_disk_list_server_segs, scrub_disk_load_server_unloaded, scrub_disk_prefetch_server,
    scrub_disk_save_server_unloaded, scrub_disk_should_force_keyframe_per_seg,
    scrub_disk_spill_server_segment, scrub_disk_take_or_load_server_unloaded,
    scrub_disk_truncate_after,
};
use super::scrub_disk_types::DiskServerSegMeta;
use super::scrub_perf::*;
use super::scrub_server_diff::*;
use super::scrub_server_journal::*;
use super::scrub_server_types::*;
use super::snapshots::*;
use super::types::*;
use horizon_client::{
    chunk::Chunk,
    containers::BlockEntity,
    fast_hash::FxHashMap,
    gamerules::GameRules,
    items::ItemStack,
    raid::Raids,
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    world::{HealthRules, Weather},
    worldborder::WorldBorder,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::BlockPos,
    ticks::ChunkTicks,
};
use horizon_world::level::Ticks;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::Ordering,
    },
};


use super::scrub_server::*;


thread_local! {
    static SERVER_JOURNAL: RefCell<ServerScrubJournal> = RefCell::new(ServerScrubJournal::default());
}

static SERVER_MIN_TICK: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-1);
static SERVER_MAX_TICK: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-1);

pub fn update_cached_server_range(range: Option<(i64, i64)>) {
    if let Some((min, max)) = range {
        SERVER_MIN_TICK.store(min, std::sync::atomic::Ordering::Release);
        SERVER_MAX_TICK.store(max, std::sync::atomic::Ordering::Release);
    } else {
        SERVER_MIN_TICK.store(-1, std::sync::atomic::Ordering::Release);
        SERVER_MAX_TICK.store(-1, std::sync::atomic::Ordering::Release);
    }
}

pub fn cached_server_scrub_time_range() -> Option<(i64, i64)> {
    let min = SERVER_MIN_TICK.load(std::sync::atomic::Ordering::Acquire);
    let max = SERVER_MAX_TICK.load(std::sync::atomic::Ordering::Acquire);
    if min >= 0 && max >= min {
        Some((min, max))
    } else {
        None
    }
}

const SERVER_POST_LOAD_SETTLE_TICKS: u32 = 3;

thread_local! {
    static SERVER_POST_LOAD_SETTLE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub fn server_owner_is_loading(srv: &Game<'_>) -> bool {
    let Some(host) = srv.lan.as_ref() else {
        return false;
    };
    let owner_uuid = host.owner.as_ref().map(|o| o.uuid);
    let mut saw_owner = false;
    for g in host.hub.guests.as_slice() {
        if g.address == horizon_client::lan::conn::MEMORY_ADDRESS
            && owner_uuid.is_none_or(|u| g.uuid == u)
            && g.participates_online()
        {
            saw_owner = true;
            if g.loading || !g.loaded || g.sent_chunks.is_empty() {
                return true;
            }
        }
    }
    !saw_owner && host.hub.guests.as_slice().is_empty()
}

pub fn update_server_load_settle(srv: &Game<'_>) {
    if server_owner_is_loading(srv) {
        SERVER_POST_LOAD_SETTLE.with(|c| c.set(0));
        return;
    }
    SERVER_POST_LOAD_SETTLE.with(|c| {
        let cur = c.get();
        if cur < SERVER_POST_LOAD_SETTLE_TICKS {
            c.set(cur + 1);
        }
    });
}

fn is_server_post_load_settling(srv: &Game<'_>) -> bool {
    server_owner_is_loading(srv)
        || SERVER_POST_LOAD_SETTLE.with(|c| c.get() < SERVER_POST_LOAD_SETTLE_TICKS)
}

pub fn record_server_tick(game: &mut Game<'_>) {
    record_server_tick_mode(game, false);
}

pub fn record_initial_server_tick(game: &mut Game<'_>) {
    record_server_tick_mode(game, true);
}

fn record_server_tick_mode(game: &mut Game<'_>, only_if_empty: bool) {
    if !with_state(|st| st.scrub_enabled) {
        return;
    }
    if is_server_post_load_settling(game) {
        return;
    }
    let is_empty = SERVER_JOURNAL.with(|cell| cell.borrow().segments.is_empty());
    if !only_if_empty && !game.clock.runs_normally() && !is_empty {
        return;
    }
    if only_if_empty && !is_empty {
        return;
    }
    promote_world_block_entity_tickers(&mut game.world);
    for parked in game.levels.parked.values_mut() {
        promote_world_block_entity_tickers(&mut parked.world);
    }
    SERVER_JOURNAL.with(|cell| {
        let mut j = cell.borrow_mut();
        if only_if_empty && !j.segments.is_empty() {
            return;
        }
        j.record_tick_inner(game);
        update_cached_server_range(j.time_range());
    });
    api_record_scrub_custom_tick(game.world.game_time);
}

pub fn handle_server_chunks_loaded(game: &mut Game<'_>) {
    if game.world.loaded_chunks.is_empty()
        || game.integrated.is_some()
        || game.remote.is_some()
        || !with_state(|st| st.scrub_enabled)
    {
        return;
    }
    let now = game.world.game_time;
    let keys: Vec<(i32, i32)> = game
        .world
        .loaded_chunks
        .iter()
        .map(|&(cx, cz, _)| (cx, cz))
        .collect();
    SERVER_JOURNAL.with(|cell| {
        cell.borrow_mut()
            .unloaded
            .observe_loaded_keys(game, &keys, now);
    });
}

pub fn handle_server_chunks_snapshot_or_unload(
    game: &mut Game<'_>,
    chunks: &[std::sync::Arc<horizon_client::chunk::Chunk>],
) {
    if chunks.is_empty()
        || game.integrated.is_some()
        || game.remote.is_some()
        || !with_state(|st| st.scrub_enabled)
    {
        return;
    }
    let now = game.world.game_time;
    SERVER_JOURNAL.with(|cell| {
        cell.borrow_mut()
            .unloaded
            .observe_unloading_chunks(game, chunks, now);
    });
}

pub fn handle_server_chunk_unload(game: &mut Game<'_>, dimension: &str, chunk: [i32; 2]) {
    wait_if_bg_disk_copying_world();
    bump_chunk_unload_epoch();
    if !with_state(|st| st.scrub_enabled) {
        return;
    }
    let dim = Dim::from_id(dimension);
    let now = game.world.game_time;
    SERVER_JOURNAL.with(|cell| {
        cell.borrow_mut()
            .unloaded
            .on_chunk_unloaded(game, dim, chunk[0], chunk[1], now);
    });
}

#[derive(Clone)]
struct CachedServerScrub {
    target_tick: i64,
    result: (Arc<TimelineSnapshot>, Vec<UnloadedChunkRestore>, Vec<PathBuf>),
}

static PRE_MAT_IN_FLIGHT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static PRE_MAT_WANTED_TICK: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(i64::MIN);
static PRE_MAT_CACHED_TICK: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(i64::MIN);
static PRE_MAT_CACHE_HITS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

thread_local! {
    static CACHED_SERVER_SCRUB: RefCell<Option<CachedServerScrub>> = const { RefCell::new(None) };
}

struct PreMatFlightGuard;
impl Drop for PreMatFlightGuard {
    fn drop(&mut self) {
        PRE_MAT_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
    }
}

pub fn request_pre_materialize_target(target_tick: i64) -> bool {
    if PRE_MAT_CACHED_TICK.load(std::sync::atomic::Ordering::Acquire) == target_tick {
        return false;
    }
    PRE_MAT_WANTED_TICK.store(target_tick, std::sync::atomic::Ordering::Release);
    PRE_MAT_IN_FLIGHT
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_ok()
}

pub fn cancel_pre_materialize_target() {
    PRE_MAT_WANTED_TICK.store(i64::MIN, std::sync::atomic::Ordering::Release);
}

pub fn release_pre_materialize_in_flight() {
    PRE_MAT_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
}

pub fn scrub_premat_telemetry() -> (i64, u64) {
    (
        PRE_MAT_CACHED_TICK.load(std::sync::atomic::Ordering::Acquire),
        PRE_MAT_CACHE_HITS.load(std::sync::atomic::Ordering::Relaxed),
    )
}

pub fn clear_cached_materialization() {
    PRE_MAT_CACHED_TICK.store(i64::MIN, std::sync::atomic::Ordering::Release);
    CACHED_SERVER_SCRUB.with(|c| *c.borrow_mut() = None);
}

fn materialize_server_scrub_inner(
    game: &Game<'_>,
    target_tick: i64,
    count_hit: bool,
) -> Option<(Arc<TimelineSnapshot>, Vec<UnloadedChunkRestore>, Vec<PathBuf>)> {
    if let Some(cached) = CACHED_SERVER_SCRUB.with(|c| {
        c.borrow().as_ref().and_then(|m| {
            if m.target_tick == target_tick {
                Some(m.result.clone())
            } else {
                None
            }
        })
    }) {
        if count_hit {
            PRE_MAT_CACHE_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        return Some(cached);
    }
    SERVER_JOURNAL.with(|cell| {
        let mut j = cell.borrow_mut();
        j.sync_disk_segs_if_changed();
        let snap = j.materialize_tick_with_disk(game, target_tick)?;
        j.ensure_disk_unloaded_loaded(game);
        let (touched_unloaded, future_region_files) =
            j.unloaded.build_unloaded_restores(game, snap.game_time);
        let res = (snap, touched_unloaded, future_region_files);
        CACHED_SERVER_SCRUB.with(|c| {
            *c.borrow_mut() = Some(CachedServerScrub {
                target_tick,
                result: res.clone(),
            });
        });
        PRE_MAT_CACHED_TICK.store(target_tick, std::sync::atomic::Ordering::Release);
        Some(res)
    })
}

pub fn pre_materialize_server_scrub(game: &Game<'_>, target_tick: i64) {
    let _guard = PreMatFlightGuard;
    let mut cur = target_tick;
    for _ in 0..4 {
        if !is_scrubbing()
            || cur == i64::MIN
            || PRE_MAT_WANTED_TICK.load(std::sync::atomic::Ordering::Acquire) != cur
        {
            let latest = PRE_MAT_WANTED_TICK.load(std::sync::atomic::Ordering::Acquire);
            if is_scrubbing() && latest != i64::MIN && latest != cur {
                cur = latest;
                continue;
            }
            return;
        }
        let already_cached = CACHED_SERVER_SCRUB.with(|c| {
            c.borrow()
                .as_ref()
                .is_some_and(|m| m.target_tick == cur)
        });
        if already_cached {
            PRE_MAT_CACHED_TICK.store(cur, std::sync::atomic::Ordering::Release);
        } else {
            let _ = materialize_server_scrub_inner(game, cur, false);
        }
        let latest = PRE_MAT_WANTED_TICK.load(std::sync::atomic::Ordering::Acquire);
        if !is_scrubbing() || latest == i64::MIN || latest == cur {
            break;
        }
        cur = latest;
    }
}

pub fn materialize_server_scrub(
    game: &Game<'_>,
    target_tick: i64,
) -> Option<(Arc<TimelineSnapshot>, Vec<UnloadedChunkRestore>, Vec<PathBuf>)> {
    materialize_server_scrub_inner(game, target_tick, true)
}

pub fn get_server_snapshot_for_tick(target_tick: i64) -> Option<Arc<TimelineSnapshot>> {
    SERVER_JOURNAL.with(|cell| cell.borrow().materialize_tick(target_tick))
}

pub fn truncate_server_scrub_after(max_tick: i64) {
    clear_cached_materialization();
    api_truncate_scrub_custom_after(max_tick);
    SERVER_JOURNAL.with(|cell| {
        let mut j = cell.borrow_mut();
        j.truncate_after_inner(max_tick);
        update_cached_server_range(j.time_range());
    });
}

pub fn server_scrub_time_range() -> Option<(i64, i64)> {
    SERVER_JOURNAL.with(|cell| {
        let mut j = cell.borrow_mut();
        j.sync_disk_segs_if_changed();
        j.time_range()
    })
}

pub fn server_scrub_ram_time_range() -> Option<(i64, i64)> {
    SERVER_JOURNAL.with(|cell| cell.borrow().ram_time_range())
}

pub fn init_server_scrub_from_disk(_game: &Game<'_>) {
    clear_cached_materialization();
    SERVER_JOURNAL.with(|cell| {
        let mut j = cell.borrow_mut();
        j.sync_disk_segs_if_changed();
        if let Some(last_disk) = j.disk_segments.last()
            && j.last_recorded_tick.is_none_or(|t| t < last_disk.max_tick)
        {
            j.last_recorded_tick = Some(last_disk.max_tick);
            j.force_new_keyframe_segment = true;
        }
        let max_disk_t = j.disk_segments.last().map(|s| s.max_tick);
        let min_disk_t = j.disk_segments.first().map(|s| s.min_tick);
        if !j.disk_segments.is_empty() && scrub_disk_has_server_unloaded() {
            j.pending_disk_unloaded = true;
            j.pending_disk_unloaded_min_tick = min_disk_t;
            j.pending_disk_unloaded_max_tick = max_disk_t;
        } else {
            j.pending_disk_unloaded = false;
            j.pending_disk_unloaded_min_tick = None;
            j.pending_disk_unloaded_max_tick = None;
        }
        update_cached_server_range(j.time_range());
    });
}

pub fn flush_server_scrub_to_disk(game: &Game<'_>) {
    if !scrub_disk_is_open() {
        return;
    }
    SERVER_JOURNAL.with(|cell| {
        let mut j = cell.borrow_mut();
        j.sync_disk_segs_if_changed();
        let len = j.segments.len();
        if len > 1 {
            let mut known = std::mem::take(&mut j.seal_known_mobs);
            for idx in 0..(len - 1) {
                j.segments[idx].seal_mobs_to_rrtl(&mut known);
            }
            j.seal_known_mobs = known;
        }
        for idx in 0..len {
            let is_tail = idx + 1 == len;
            j.spill_segment_to_disk(game, idx, is_tail);
        }
        if (!j.segments.is_empty() || !j.disk_segments.is_empty())
            && j.unloaded.dirty_rev != j.unloaded_saved_rev
        {
            j.ensure_disk_unloaded_loaded(game);
            scrub_disk_save_server_unloaded(game, &j.unloaded);
            j.unloaded_saved_rev = j.unloaded.dirty_rev;
        }
        j.sync_disk_segs_if_changed();
        update_cached_server_range(j.time_range());
    });
}

pub fn reset_server_load_settle() {
    SERVER_POST_LOAD_SETTLE.with(|c| c.set(0));
}

pub fn clear_server_scrub() {
    cancel_pre_materialize_target();
    PRE_MAT_CACHE_HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    clear_cached_materialization();
    api_clear_scrub_custom();
    SERVER_JOURNAL.with(|cell| {
        let mut j = cell.borrow_mut();
        j.clear_inner();
        update_cached_server_range(None);
    });
}
