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

pub fn get_server_snapshot_for_tick(
    game: &Game<'_>,
    target_tick: i64,
) -> Option<Arc<TimelineSnapshot>> {
    SERVER_JOURNAL.with(|cell| cell.borrow().materialize_tick(game, target_tick))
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
    set_server_journal_mem_summary(String::new());
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct SealedFullMobsPayload {
    pub header_mobs: Vec<(u16, Vec<DiskMobFull>)>,
    pub spawn_mobs: Vec<(u16, u16, u32, DiskMobFull)>,
}

pub fn seal_segment_full_mobs(seg: &mut ServerSegment, game: &Game<'_>) {
    if seg.sealed_full_mobs.is_some() || seg.sealed_mob_patches.is_none() {
        return;
    }
    let reg = Some(game.pack.assets.registry);
    let mut header_mobs_enc: Vec<(u16, Vec<DiskMobFull>)> = Vec::new();
    for (dim, list) in std::mem::take(&mut seg.header_mobs) {
        if list.is_empty() {
            continue;
        }
        let d_idx = match seg.dim_table.iter().position(|d| *d == dim) {
            Some(i) => i as u16,
            None => {
                let i = seg.dim_table.len() as u16;
                seg.dim_table.push(dim);
                i
            }
        };
        let enc: Vec<DiskMobFull> = list
            .iter()
            .map(|m| mob_full_to_disk(m, None, reg))
            .collect();
        header_mobs_enc.push((d_idx, enc));
    }
    seg.header_mobs.shrink_to_fit();

    let mut spawn_mobs_enc: Vec<(u16, u16, u32, DiskMobFull)> = Vec::new();
    for (t_idx, rec) in seg.ticks.iter_mut().enumerate() {
        for (dim, lrec) in rec.levels.iter_mut() {
            let Some(d) = lrec.deltas.as_mut() else {
                continue;
            };
            if !d.mob_changes.iter().any(|(_, opt)| opt.is_some()) {
                continue;
            }
            let d_idx = match seg.dim_table.iter().position(|x| x == dim) {
                Some(i) => i as u16,
                None => {
                    let i = seg.dim_table.len() as u16;
                    seg.dim_table.push(*dim);
                    i
                }
            };
            let mut kept = Vec::new();
            for (id, opt) in std::mem::take(&mut d.mob_changes) {
                match opt {
                    Some(m) => {
                        spawn_mobs_enc.push((t_idx as u16, d_idx, id, mob_full_to_disk(&m, None, reg)));
                    }
                    None => kept.push((id, None)),
                }
            }
            kept.shrink_to_fit();
            d.mob_changes = kept;
            if d.is_empty() {
                lrec.deltas = None;
            }
        }
    }

    if header_mobs_enc.is_empty() && spawn_mobs_enc.is_empty() {
        seg.sealed_full_mobs = Some(RrtlBlob::RamZlib {
            data: Vec::new(),
            raw_len: 0,
        });
        return;
    }
    let payload = SealedFullMobsPayload {
        header_mobs: header_mobs_enc,
        spawn_mobs: spawn_mobs_enc,
    };
    if let Ok(raw) = rrbin_encode(&payload) {
        let raw_len = raw.len();
        let data = horizon_world::compression::Compression::Zlib
            .encode(&raw)
            .unwrap_or(raw);
        seg.sealed_full_mobs = Some(RrtlBlob::RamZlib { data, raw_len });
    }
}

pub fn decode_segment_full_mobs(blob: &RrtlBlob) -> Option<SealedFullMobsPayload> {
    if blob.raw_bytes() == 0 {
        return None;
    }
    let raw = rrtl_decode_blob_raw(blob)?;
    rrbin_decode(&raw).ok()
}

fn be_variant_tag(be: &BlockEntity) -> &'static str {
    match be {
        BlockEntity::Chest(_) => "Chest",
        BlockEntity::Furnace(_) => "Furnace",
        BlockEntity::Brewing(_) => "Brewing",
        BlockEntity::Sign(_) => "Sign",
        BlockEntity::Jukebox(_) => "Jukebox",
        BlockEntity::Beacon(_) => "Beacon",
        BlockEntity::Lectern(_) => "Lectern",
        BlockEntity::Sculk(_) => "Sculk",
        BlockEntity::CreakingHeart(_) => "CreakingHeart",
        BlockEntity::Banner(_) => "Banner",
        BlockEntity::CopperGolemStatue(_) => "CopperGolemStatue",
        BlockEntity::Crafter(_) => "Crafter",
        BlockEntity::Spawner(_) => "Spawner",
        BlockEntity::TrialSpawner(_) => "TrialSpawner",
        BlockEntity::Vault(_) => "Vault",
        BlockEntity::Beehive(_) => "Beehive",
        BlockEntity::CommandBlock(_) => "CommandBlock",
        BlockEntity::Campfire(_) => "Campfire",
        BlockEntity::Skull(_) => "Skull",
        BlockEntity::EndGateway(_) => "EndGateway",
        BlockEntity::EndPortal => "EndPortal",
        BlockEntity::DaylightDetector => "DaylightDetector",
        BlockEntity::Bell => "Bell",
        BlockEntity::Conduit(_) => "Conduit",
        BlockEntity::EnchantingTable => "EnchantingTable",
        BlockEntity::Brushable(_) => "Brushable",
        BlockEntity::Shelf(_) => "Shelf",
        BlockEntity::ChiseledBookshelf(_) => "ChiseledBookshelf",
        BlockEntity::Mod(_) => "Mod",
        BlockEntity::PotentSulfur(_) => "PotentSulfur",
        BlockEntity::StructureBlock(_) => "StructureBlock",
        BlockEntity::JigsawBlock(_) => "JigsawBlock",
        BlockEntity::TestBlock(_) => "TestBlock",
        BlockEntity::TestInstanceBlock(_) => "TestInstanceBlock",
    }
}

pub fn compute_server_journal_mem_summary(
    segments: &VecDeque<ServerSegment>,
    unloaded: &UnloadedChunkJournal,
) -> String {
    let mut ticks = 0usize;
    let mut kf_segs = 0usize;
    let mut deltas_some = 0usize;
    let mut chunk_ch = 0usize;
    let mut be_ch = 0usize;
    let mut tick_ch = 0usize;
    let mut inh_ch = 0usize;
    let mut raw_ch = 0usize;
    let mut uuid_ch = 0usize;
    let mut drop_ch = 0usize;
    let mut cart_ch = 0usize;
    let mut hdr_mobs_live = 0usize;
    let mut spawn_mobs_live = 0usize;
    let mut full_mobs_ram = 0usize;
    let mut full_mobs_raw = 0usize;
    let mut world_deltas_ram = 0usize;
    let mut world_deltas_raw = 0usize;
    let mut hdr_zlib_ram = 0usize;
    let mut hdr_zlib_raw = 0usize;
    let mut w_cnt = [0u64; 5];

    let mut uniq_chunks: HashSet<usize> = HashSet::new();
    let mut uniq_sections: HashSet<usize> = HashSet::new();
    let mut latest_kf_secs: HashSet<usize> = HashSet::new();
    let mut uniq_rare: HashSet<usize> = HashSet::new();
    let mut uniq_globals: HashSet<usize> = HashSet::new();
    let mut uniq_guests: HashSet<usize> = HashSet::new();
    let mut uniq_guest_rare: HashSet<usize> = HashSet::new();
    let mut uniq_ordered: HashSet<usize> = HashSet::new();
    let mut be_counts: HashMap<&'static str, usize> = HashMap::new();

    if let Some(last_kf) = segments.iter().rev().find(|s| !s.header_chunks.is_empty()) {
        for map in last_kf.header_chunks.values() {
            for c in map.values() {
                for s in &c.sections {
                    latest_kf_secs.insert(Arc::as_ptr(s) as usize);
                }
            }
        }
    }

    for seg in segments {
        ticks += seg.ticks.len();
        if seg.is_keyframe {
            kf_segs += 1;
        }
        for i in 0..5 {
            w_cnt[i] += u64::from(seg.sealed_world_counts[i]);
        }
        for list in seg.header_mobs.values() {
            hdr_mobs_live += list.len();
        }
        if let Some(blob) = &seg.sealed_full_mobs {
            full_mobs_ram += blob.ram_bytes();
            full_mobs_raw += blob.raw_bytes();
        }
        if let Some(blob) = &seg.sealed_world_deltas {
            world_deltas_ram += blob.ram_bytes();
            world_deltas_raw += blob.raw_bytes();
        }
        if let Some(handle) = &seg.sealed_header {
            hdr_zlib_ram += handle.ram_bytes();
            hdr_zlib_raw += handle.raw_bytes();
        }
        for map in seg.header_chunks.values() {
            for c in map.values() {
                if uniq_chunks.insert(Arc::as_ptr(c) as usize) {
                    for s in &c.sections {
                        uniq_sections.insert(Arc::as_ptr(s) as usize);
                    }
                }
            }
        }
        for rec in &seg.ticks {
            uniq_globals.insert(Arc::as_ptr(&rec.globals) as usize);
            uniq_guests.insert(Arc::as_ptr(&rec.guests) as *const () as usize);
            for g in rec.guests.iter() {
                uniq_guest_rare.insert(Arc::as_ptr(&g.rare) as usize);
            }
            uniq_ordered.insert(Arc::as_ptr(&rec.ordered_state) as usize);
            for (_, lrec) in rec.levels.iter() {
                uniq_rare.insert(Arc::as_ptr(&lrec.rare) as usize);
                if let Some(d) = lrec.deltas.as_deref() {
                    deltas_some += 1;
                    chunk_ch += d.chunk_changes.len();
                    for (_, opt_c) in d.chunk_changes.iter() {
                        if let Some(c) = opt_c
                            && uniq_chunks.insert(Arc::as_ptr(c) as usize)
                        {
                            for s in &c.sections {
                                uniq_sections.insert(Arc::as_ptr(s) as usize);
                            }
                        }
                    }
                    be_ch += d.be_changes.len();
                    for (_, opt_be) in d.be_changes.iter() {
                        if let Some(be) = opt_be {
                            *be_counts.entry(be_variant_tag(be)).or_insert(0) += 1;
                        }
                    }
                    tick_ch += d.chunk_tick_changes.len();
                    inh_ch += d.inhabited_changes.len();
                    raw_ch += d.persist_raw_changes.len();
                    uuid_ch += d.persist_uuid_changes.len();
                    drop_ch += d.dropped_changes.len();
                    cart_ch += d.carts_changes.len();
                    spawn_mobs_live += d.mob_changes.iter().filter(|(_, o)| o.is_some()).count();
                }
            }
        }
    }
    let dead_kf_secs = uniq_sections
        .iter()
        .filter(|p| !latest_kf_secs.contains(*p))
        .count();
    let mut unl_secs: HashSet<usize> = HashSet::new();
    let mut unl_mobs = 0usize;
    let mut unl_bes = 0usize;
    let mut unl_sealed = 0usize;
    let mut unl_zlib = 0usize;
    for b in unloaded.baselines.values() {
        match &b.data {
            BaselineData::Live {
                chunk,
                block_entities,
                entities,
                ..
            } => {
                for s in &chunk.sections {
                    let p = Arc::as_ptr(s) as usize;
                    if !latest_kf_secs.contains(&p) && !uniq_sections.contains(&p) {
                        unl_secs.insert(p);
                    }
                }
                unl_mobs += entities.mobs.len();
                unl_bes += block_entities.len();
            }
            BaselineData::Sealed(z) => {
                unl_sealed += 1;
                unl_zlib += z.len();
            }
        }
    }
    let top_be = be_counts
        .into_iter()
        .max_by_key(|&(_, n)| n)
        .map_or_else(|| "none".to_owned(), |(k, n)| format!("{k}({n})"));
    let unl_hist: usize = unloaded.history.values().map(|v| v.len()).sum();
    format!(
        "├── Journal Buckets: segs={} (kf={}) ticks={} deltas_some={} uniq(rare={}, glob={}, guest={}, grare={}, ord={})\n\
         ├── World Deltas: chunk_ch={} uniq(chunks={}, secs={}, dead_kf_secs={}) hdr_zlib={:.2}MB (raw={:.2}MB) be_ch={} [top={}] tick_ch={} inh_ch={}\n\
         ├── Sealed World: zlib={:.2}MB (raw={:.2}MB) cnt(ch_full={}, ch_patch={}, be={}, tick={}, ent={}) unl(base={}, sealed={}/{:.2}MB, hist={}, extra_secs={}, mobs={}, bes={})\n\
         └── Entity Buckets: hdr_mobs={} spawn_mobs={} full_mobs_zlib={:.2}MB (raw={:.2}MB) drop_ch={} cart_ch={} raw_ch={} uuid_ch={}\n",
        segments.len(),
        kf_segs,
        ticks,
        deltas_some,
        uniq_rare.len(),
        uniq_globals.len(),
        uniq_guests.len(),
        uniq_guest_rare.len(),
        uniq_ordered.len(),
        chunk_ch,
        uniq_chunks.len(),
        uniq_sections.len(),
        dead_kf_secs,
        hdr_zlib_ram as f64 / 1_048_576.0,
        hdr_zlib_raw as f64 / 1_048_576.0,
        be_ch,
        top_be,
        tick_ch,
        inh_ch,
        world_deltas_ram as f64 / 1_048_576.0,
        world_deltas_raw as f64 / 1_048_576.0,
        w_cnt[0],
        w_cnt[1],
        w_cnt[2],
        w_cnt[3],
        w_cnt[4],
        unloaded.baselines.len(),
        unl_sealed,
        unl_zlib as f64 / 1_048_576.0,
        unl_hist,
        unl_secs.len(),
        unl_mobs,
        unl_bes,
        hdr_mobs_live,
        spawn_mobs_live,
        full_mobs_ram as f64 / 1_048_576.0,
        full_mobs_raw as f64 / 1_048_576.0,
        drop_ch,
        cart_ch,
        raw_ch,
        uuid_ch,
    )
}
