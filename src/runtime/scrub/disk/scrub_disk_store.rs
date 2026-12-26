use super::super::{Dim, Game};
use super::scrub_continuity::ClientContinuityTick;
use super::scrub_disk_client_codec::*;
use super::scrub_disk_codec::*;
use super::scrub_disk_pools_codec::*;
use super::scrub_disk_server_codec::*;
use super::scrub_disk_types::*;
use super::scrub_server_journal::UnloadedChunkJournal;
use super::scrub_server_types::ServerSegment;
use super::scrub_timeline::TickHistoryFrame;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::cell::RefCell;


pub const CLIENT_BLOCKS_LRU_CAP: usize = 256;
pub const CLIENT_FULL_LRU_CAP: usize = 24;
pub const CLIENT_DECODED_LRU_CAP: usize = 24;
pub const SERVER_SEG_LRU_CAP: usize = 24;
pub const PREFETCH_CLIENT_CAP: usize = 8;
pub const PREFETCH_SERVER_CAP: usize = 16;

pub static SCRUB_DISK_LIMIT_BYTES: AtomicU64 =
    AtomicU64::new(DEFAULT_SCRUB_DISK_LIMIT_MB as u64 * 1024 * 1024);
pub static SCRUB_DISK_USED_BYTES: AtomicU64 = AtomicU64::new(0);
pub static SCRUB_DISK_RAW_BYTES: AtomicU64 = AtomicU64::new(0);
pub static SCRUB_DISK_SEG_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SCRUB_DISK_CLIENT_MIN_TICK: AtomicI64 = AtomicI64::new(i64::MAX);
pub static SCRUB_DISK_SERVER_MIN_TICK: AtomicI64 = AtomicI64::new(i64::MAX);
pub static SCRUB_DISK_WORLD_GEN: AtomicU64 = AtomicU64::new(0);
pub static SCRUB_DISK_INDEX_REV: AtomicU64 = AtomicU64::new(1);
pub static SCRUB_DISK_ACTIVE: AtomicBool = AtomicBool::new(false);
pub static SCRUB_DISK_LRU_EPOCH: AtomicU64 = AtomicU64::new(1);

pub fn scrub_disk_is_open() -> bool {
    SCRUB_DISK_ACTIVE.load(Ordering::Acquire)
}

pub struct DecodedDiskClientSeg {
    pub frames: Vec<TickHistoryFrame>,
    pub continuity: Vec<ClientContinuityTick>,
}

#[derive(Clone, Debug)]
pub struct ScrubDiskStats {
    pub used_bytes: u64,
    pub raw_bytes: u64,
    pub limit_bytes: u64,
    pub client_segments: usize,
    pub server_segments: usize,
    pub client_min_tick: Option<i64>,
    pub client_max_tick: Option<i64>,
    pub server_min_tick: Option<i64>,
    pub server_max_tick: Option<i64>,
}


pub struct ScrubDiskState {
    pub world_gen: u64,
    pub dir: PathBuf,
    pub index: DiskScrubIndex,
    pub pools_bytes: u64,
    pub pools_raw_bytes: u64,
    pub unloaded_bytes: u64,
    pub unloaded_raw_bytes: u64,
    pub pending_client: HashMap<u64, Arc<(DiskClientSegBlocks, DiskClientSegFull)>>,
    pub pending_server: HashMap<u64, Arc<DiskServerSegPayload>>,
    pub pending_pools: Option<Arc<DiskClientPools>>,
    pub pending_unloaded: Option<Arc<DiskServerUnloadedPayload>>,
    pub has_disk_client_pools: bool,
    pub has_disk_server_unloaded: bool,
    pub startup_client_pools: Option<Option<DiskClientPools>>,
    pub startup_server_unloaded: Option<Option<DiskServerUnloadedPayload>>,
}

#[derive(Default)]
pub struct SharedPrefetchCache {
    pub epoch: u64,
    pub client_full: VecDeque<(u64, Arc<(DiskClientSegBlocks, DiskClientSegFull)>)>,
    pub server_payload: VecDeque<(u64, Arc<DiskServerSegPayload>)>,
}

pub enum PrefetchReq {
    Client(u64, Vec<u64>),
    Server(u64, Vec<u64>),
    StartupPools {
        world_gen: u64,
        dir: PathBuf,
        load_client: bool,
        load_server: bool,
    },
    Barrier(mpsc::Sender<()>),
}

pub static SCRUB_DISK_STATE: Mutex<Option<ScrubDiskState>> = Mutex::new(None);
pub static SHARED_PREFETCH: Mutex<SharedPrefetchCache> = Mutex::new(SharedPrefetchCache {
    epoch: 0,
    client_full: VecDeque::new(),
    server_payload: VecDeque::new(),
});
pub static WRITER_TX: OnceLock<mpsc::Sender<DiskWriteJob>> = OnceLock::new();
pub static PREFETCH_TX: OnceLock<mpsc::Sender<PrefetchReq>> = OnceLock::new();


pub fn scrub_disk_dir(world_root: &Path) -> PathBuf {
    world_root.join("rreturn").join("scrub_timeline")
}

pub fn set_scrub_disk_limit_bytes(limit: u64) {
    let clamped = limit.max(4096);
    SCRUB_DISK_LIMIT_BYTES.store(clamped, Ordering::Release);
    let evicted = {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(st) = guard.as_mut() {
            let ev = enforce_budget_locked(st);
            sync_atomics_locked(st);
            let idx = st.index.clone();
            let dir = st.dir.clone();
            let world_gen = st.world_gen;
            drop(guard);
            let _ = writer_tx().send(DiskWriteJob::WriteIndex {
                world_gen,
                dir,
                index: idx,
            });
            ev
        } else {
            Vec::new()
        }
    };
    if !evicted.is_empty() {
        let _ = writer_tx().send(DiskWriteJob::RemoveFiles(evicted));
    }
}

pub fn scrub_disk_limit_bytes() -> u64 {
    SCRUB_DISK_LIMIT_BYTES.load(Ordering::Acquire)
}

pub fn scrub_disk_should_force_keyframe_per_seg() -> bool {
    scrub_disk_limit_bytes() < 64 * 1024 * 1024
}

fn total_used_bytes_locked(st: &ScrubDiskState) -> u64 {
    let c_bytes: u64 = st.index.client_segs.iter().map(|s| s.compressed_bytes).sum();
    let s_bytes: u64 = st.index.server_segs.iter().map(|s| s.compressed_bytes).sum();
    c_bytes + s_bytes + st.pools_bytes + st.unloaded_bytes + st.index.meta_bytes
}

fn total_raw_bytes_locked(st: &ScrubDiskState) -> u64 {
    let c_raw: u64 = st.index.client_segs.iter().map(|s| s.raw_bytes).sum();
    let s_raw: u64 = st.index.server_segs.iter().map(|s| s.raw_bytes).sum();
    c_raw + s_raw + st.pools_raw_bytes + st.unloaded_raw_bytes
}

pub fn sync_atomics_locked(st: &ScrubDiskState) {
    let used = total_used_bytes_locked(st);
    let raw = total_raw_bytes_locked(st);
    let cnt = st.index.client_segs.len() + st.index.server_segs.len();
    let c_min = st
        .index
        .client_segs
        .iter()
        .map(|s| s.min_tick)
        .min()
        .unwrap_or(i64::MAX);
    let s_min = st
        .index
        .server_segs
        .iter()
        .map(|s| s.min_tick)
        .min()
        .unwrap_or(i64::MAX);
    SCRUB_DISK_USED_BYTES.store(used, Ordering::Release);
    SCRUB_DISK_RAW_BYTES.store(raw, Ordering::Release);
    SCRUB_DISK_SEG_COUNT.store(cnt, Ordering::Release);
    SCRUB_DISK_CLIENT_MIN_TICK.store(c_min, Ordering::Release);
    SCRUB_DISK_SERVER_MIN_TICK.store(s_min, Ordering::Release);
    SCRUB_DISK_INDEX_REV.fetch_add(1, Ordering::AcqRel);
}

fn reset_atomics_empty() {
    SCRUB_DISK_USED_BYTES.store(0, Ordering::Release);
    SCRUB_DISK_RAW_BYTES.store(0, Ordering::Release);
    SCRUB_DISK_SEG_COUNT.store(0, Ordering::Release);
    SCRUB_DISK_CLIENT_MIN_TICK.store(i64::MAX, Ordering::Release);
    SCRUB_DISK_SERVER_MIN_TICK.store(i64::MAX, Ordering::Release);
    SCRUB_DISK_INDEX_REV.fetch_add(1, Ordering::AcqRel);
}

pub fn enforce_budget_locked(st: &mut ScrubDiskState) -> Vec<PathBuf> {
    let limit = SCRUB_DISK_LIMIT_BYTES.load(Ordering::Acquire);
    let mut to_remove = Vec::new();
    loop {
        let used = total_used_bytes_locked(st);
        if used <= limit {
            break;
        }
        let can_pop_client = st.index.client_segs.len() > 1
            || (st.index.client_segs.len() == 1 && st.index.server_segs.is_empty());
        let server_group_end = if st.index.server_segs.len() > 1 {
            st.index
                .server_segs
                .iter()
                .enumerate()
                .skip(1)
                .find(|(_, s)| s.is_keyframe)
                .map(|(i, _)| i)
        } else {
            None
        };
        let can_pop_server_group = server_group_end.is_some();
        if !can_pop_client && !can_pop_server_group {
            break;
        }
        let pop_client = match (
            can_pop_client.then(|| st.index.client_segs.first().map(|s| s.min_tick)).flatten(),
            can_pop_server_group
                .then(|| st.index.server_segs.first().map(|s| s.min_tick))
                .flatten(),
        ) {
            (Some(ct), Some(st_tick)) => ct <= st_tick,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        if pop_client {
            let old = st.index.client_segs.remove(0);
            st.pending_client.remove(&old.seg_id);
            to_remove.push(st.dir.join(&old.filename));
        } else if let Some(grp_end) = server_group_end {
            for old in st.index.server_segs.drain(0..grp_end) {
                st.pending_server.remove(&old.seg_id);
                to_remove.push(st.dir.join(&old.filename));
            }
        }
    }
    to_remove
}

pub fn scrub_disk_flush_sync() {
    let (ack_tx, ack_rx) = mpsc::channel();
    if writer_tx().send(DiskWriteJob::Barrier(ack_tx)).is_ok() {
        let _ = ack_rx.recv();
    }
}

pub fn scrub_disk_open_world(world_root: &Path, world_seed: i64, game_time: i64) {
    let had_state = SCRUB_DISK_STATE
        .lock()
        .map(|g| g.is_some())
        .unwrap_or(false);
    if had_state {
        scrub_disk_flush_sync();
    }
    clear_thread_local_lru();
    let new_epoch = SCRUB_DISK_LRU_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    if let Ok(mut pf) = SHARED_PREFETCH.lock() {
        pf.client_full.clear();
        pf.server_payload.clear();
        pf.epoch = new_epoch;
    }
    let dir = scrub_disk_dir(world_root);
    let _ = fs::create_dir_all(&dir);
    SCRUB_DISK_ACTIVE.store(false, Ordering::Release);
    let world_gen = SCRUB_DISK_WORLD_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let loaded_idx = load_index_file(&dir);
    let mut index_dirty = loaded_idx.is_none();
    let mut index = loaded_idx.unwrap_or_else(|| DiskScrubIndex {
        version: SCRUB_DISK_FORMAT_VER,
        world_seed,
        ..Default::default()
    });
    if index.version != SCRUB_DISK_FORMAT_VER || index.world_seed != world_seed {
        index = DiskScrubIndex {
            version: SCRUB_DISK_FORMAT_VER,
            world_seed,
            ..Default::default()
        };
        index_dirty = true;
    }
    let mut to_remove = Vec::new();
    let prev_c_len = index.client_segs.len();
    index.client_segs.retain(|s| {
        let p = dir.join(&s.filename);
        let keep = p.is_file() && s.min_tick <= game_time;
        if !keep && p.is_file() {
            to_remove.push(p);
        }
        keep
    });
    if index.client_segs.len() != prev_c_len {
        index_dirty = true;
    }
    let prev_s_len = index.server_segs.len();
    index.server_segs.retain(|s| {
        let p = dir.join(&s.filename);
        let keep = p.is_file() && s.min_tick <= game_time;
        if !keep && p.is_file() {
            to_remove.push(p);
        }
        keep
    });
    if index.server_segs.len() != prev_s_len {
        index_dirty = true;
    }
    // Ensure oldest remaining server segment starts on a valid keyframe.
    if let Some(first_kf) = index.server_segs.iter().position(|s| s.is_keyframe)
        && first_kf > 0
    {
        for old in index.server_segs.drain(0..first_kf) {
            to_remove.push(dir.join(&old.filename));
        }
        index_dirty = true;
    } else if index.server_segs.first().is_some_and(|s| !s.is_keyframe) {
        for old in index.server_segs.drain(..) {
            to_remove.push(dir.join(&old.filename));
        }
        index_dirty = true;
    }
    for p in &to_remove {
        let _ = fs::remove_file(p);
    }
    let pools_bytes = fs::metadata(dir.join("c_pool.zseg")).map(|m| m.len()).unwrap_or(0);
    let unloaded_bytes = fs::metadata(dir.join("s_unloaded.zseg"))
        .map(|m| m.len())
        .unwrap_or(0);
    let index_bytes = fs::metadata(dir.join("index.bin")).map(|m| m.len()).unwrap_or(0);
    index.meta_bytes = index_bytes;
    let mut st = ScrubDiskState {
        world_gen,
        dir: dir.clone(),
        index,
        pools_bytes,
        pools_raw_bytes: pools_bytes,
        unloaded_bytes,
        unloaded_raw_bytes: unloaded_bytes,
        pending_client: HashMap::new(),
        pending_server: HashMap::new(),
        has_disk_client_pools: pools_bytes > 0,
        has_disk_server_unloaded: unloaded_bytes > 0,
        startup_client_pools: Some(None),
        startup_server_unloaded: Some(None),
        pending_pools: None,
        pending_unloaded: None,
    };
    let evicted = enforce_budget_locked(&mut st);
    if !evicted.is_empty() {
        index_dirty = true;
        for p in evicted {
            let _ = fs::remove_file(p);
        }
    }
    if index_dirty {
        save_index_file(&st.dir, &st.index);
        st.index.meta_bytes = fs::metadata(dir.join("index.bin")).map(|m| m.len()).unwrap_or(0);
    }
    let needs_clip = st.index.client_segs.iter().any(|s| s.max_tick > game_time)
        || st.index.server_segs.iter().any(|s| s.max_tick > game_time);
    {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(st);
        if let Some(st_ref) = guard.as_ref() {
            sync_atomics_locked(st_ref);
        }
        SCRUB_DISK_ACTIVE.store(true, Ordering::Release);
    }
    if needs_clip {
        scrub_disk_truncate_after(game_time);
    }
    let startup_info = {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_mut().and_then(|st| {
            let load_c = st.has_disk_client_pools && !st.index.client_segs.is_empty();
            let load_s = st.has_disk_server_unloaded && !st.index.server_segs.is_empty();
            st.startup_client_pools = if load_c { None } else { Some(None) };
            st.startup_server_unloaded = if load_s { None } else { Some(None) };
            if load_c || load_s {
                Some((st.world_gen, st.dir.clone(), load_c, load_s))
            } else {
                None
            }
        })
    };
    if let Some((wg, startup_dir, load_c, load_s)) = startup_info {
        scrub_disk_prefetch_startup_pools(wg, startup_dir, load_c, load_s);
    }
}

pub fn scrub_disk_close_world() {
    scrub_disk_flush_sync();
    clear_thread_local_lru();
    let new_epoch = SCRUB_DISK_LRU_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    if let Ok(mut pf) = SHARED_PREFETCH.lock() {
        pf.client_full.clear();
        pf.server_payload.clear();
        pf.epoch = new_epoch;
    }
    SCRUB_DISK_ACTIVE.store(false, Ordering::Release);
    SCRUB_DISK_WORLD_GEN.fetch_add(1, Ordering::AcqRel);
    let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = None;
    reset_atomics_empty();
}

pub fn scrub_disk_spill_client_segment(
    min_tick: i64,
    max_tick: i64,
    blocks: DiskClientSegBlocks,
    full: DiskClientSegFull,
) -> Option<u64> {
    let has_world_deltas = blocks.ticks.iter().any(|t| {
        !t.block_deltas.is_empty()
            || !t.section_swaps.is_empty()
            || !t.biome_deltas.is_empty()
            || !t.light_deltas.is_empty()
    });
    let has_sounds = full.frames.iter().any(|f| !f.sounds.is_empty());
    let frame_count = full.frames.len() as u32;
    let (world_gen, dir, meta, data) = {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.as_mut()?;
        if let Some(existing) = st
            .index
            .client_segs
            .iter()
            .find(|s| s.min_tick == min_tick && s.max_tick == max_tick)
        {
            return Some(existing.seg_id);
        }
        let seg_id = st.index.next_client_seg_id;
        st.index.next_client_seg_id = seg_id.saturating_add(1);
        let filename = format!("c_{seg_id:08}.zseg");
        let meta = DiskClientSegMeta {
            seg_id,
            min_tick,
            max_tick,
            frame_count,
            compressed_bytes: 0,
            raw_bytes: 0,
            block_zlib_len: 0,
            block_raw_len: 0,
            full_zlib_len: 0,
            full_raw_len: 0,
            has_world_deltas,
            has_sounds,
            crc32: 0,
            filename,
        };
        let data = Arc::new((blocks, full));
        st.index.client_segs.push(meta.clone());
        st.pending_client.insert(seg_id, Arc::clone(&data));
        sync_atomics_locked(st);
        (st.world_gen, st.dir.clone(), meta, data)
    };
    let _ = writer_tx().send(DiskWriteJob::ClientSeg {
        world_gen,
        dir,
        meta: meta.clone(),
        data,
    });
    Some(meta.seg_id)
}

pub fn scrub_disk_spill_server_segment(
    game: &Game<'_>,
    seg: &ServerSegment,
    known_seed: Option<&HashMap<Dim, HashSet<u32>>>,
    base_chunks_seed: Option<&HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>>>,
) -> Option<u64> {
    let min_tick = seg.start_tick;
    let max_tick = seg.end_tick;
    let tick_count = seg.ticks.len() as u32;
    {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.as_ref()?;
        if let Some(existing) = st
            .index
            .server_segs
            .iter()
            .find(|s| s.seg_id == seg.seg_id)
            && existing.max_tick == max_tick
            && existing.tick_count == tick_count
        {
            return Some(existing.seg_id);
        }
    }
    let payload = Arc::new(server_seg_to_disk(game, seg, known_seed, base_chunks_seed));
    let (world_gen, dir, meta) = {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.as_mut()?;
        if let Some(existing) = st
            .index
            .server_segs
            .iter()
            .find(|s| s.seg_id == seg.seg_id)
        {
            if existing.max_tick == max_tick && existing.tick_count == tick_count {
                return Some(existing.seg_id);
            }
        }
        if seg.seg_id >= st.index.next_server_seg_id {
            st.index.next_server_seg_id = seg.seg_id.saturating_add(1);
        }
        let filename = format!("s_{:08}.zseg", seg.seg_id);
        let meta = DiskServerSegMeta {
            seg_id: seg.seg_id,
            branch_id: seg.branch_id,
            parent_seg_id: seg.parent_seg_id,
            is_keyframe: seg.is_keyframe,
            min_tick,
            max_tick,
            tick_count,
            compressed_bytes: 0,
            raw_bytes: 0,
            crc32: 0,
            filename,
        };
        if let Some(slot) = st.index.server_segs.iter_mut().find(|s| s.seg_id == seg.seg_id) {
            *slot = meta.clone();
        } else {
            st.index.server_segs.push(meta.clone());
        }
        st.pending_server
            .insert(seg.seg_id, Arc::clone(&payload));
        sync_atomics_locked(st);
        (st.world_gen, st.dir.clone(), meta)
    };
    let _ = writer_tx().send(DiskWriteJob::ServerSeg {
        world_gen,
        dir,
        meta,
        payload,
    });
    Some(seg.seg_id)
}

pub fn scrub_disk_save_client_pools(pools: DiskClientPools) {
    let pools = Arc::new(pools);
    let (world_gen, dir) = {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_mut() else {
            return;
        };
        st.pending_pools = Some(Arc::clone(&pools));
        st.has_disk_client_pools = true;
        st.startup_client_pools = Some(None);
        (st.world_gen, st.dir.clone())
    };
    let _ = writer_tx().send(DiskWriteJob::ClientPools {
        world_gen,
        dir,
        pools,
    });
}

pub fn scrub_disk_save_server_unloaded(game: &Game<'_>, u: &UnloadedChunkJournal) {
    let payload = Arc::new(unloaded_to_disk(game, u));
    let (world_gen, dir) = {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_mut() else {
            return;
        };
        st.pending_unloaded = Some(Arc::clone(&payload));
        st.has_disk_server_unloaded = true;
        st.startup_server_unloaded = Some(None);
        (st.world_gen, st.dir.clone())
    };
    let _ = writer_tx().send(DiskWriteJob::ServerUnloaded {
        world_gen,
        dir,
        unloaded: payload,
    });
}

pub fn scrub_disk_load_client_pools() -> Option<DiskClientPools> {
    let (pending, path) = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.as_ref()?;
        (st.pending_pools.clone(), st.dir.join("c_pool.zseg"))
    };
    if let Some(p) = pending {
        return Some((*p).clone());
    }
    if !path.is_file() {
        return None;
    }
    read_compressed_blob(&path, SCRUB_DISK_POOL_MAGIC)
}

pub fn scrub_disk_load_server_unloaded(game: &Game<'_>) -> Option<UnloadedChunkJournal> {
    let payload = scrub_disk_load_server_unloaded_payload()?;
    Some(disk_to_unloaded(game, &payload))
}

fn scrub_disk_load_server_unloaded_payload() -> Option<DiskServerUnloadedPayload> {
    let (pending, path) = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.as_ref()?;
        (st.pending_unloaded.clone(), st.dir.join("s_unloaded.zseg"))
    };
    if let Some(u) = pending {
        return Some((*u).clone());
    }
    if !path.is_file() {
        return None;
    }
    read_compressed_blob(&path, SCRUB_DISK_UNLOADED_MAGIC)
}

pub fn scrub_disk_has_client_pools() -> bool {
    let Ok(guard) = SCRUB_DISK_STATE.lock() else {
        return false;
    };
    let Some(st) = guard.as_ref() else {
        return false;
    };
    st.pending_pools.is_some()
        || st.has_disk_client_pools
        || matches!(st.startup_client_pools, Some(Some(_)))
}

pub fn scrub_disk_try_take_client_pools() -> Option<Option<DiskClientPools>> {
    let Ok(mut guard) = SCRUB_DISK_STATE.lock() else {
        return Some(None);
    };
    let Some(st) = guard.as_mut() else {
        return Some(None);
    };
    if let Some(p) = st.pending_pools.clone() {
        st.startup_client_pools = Some(None);
        return Some(Some((*p).clone()));
    }
    match &mut st.startup_client_pools {
        None => None,
        slot @ Some(_) => slot.replace(None),
    }
}

pub fn scrub_disk_take_or_load_client_pools() -> Option<DiskClientPools> {
    if let Some(opt) = scrub_disk_try_take_client_pools() {
        return opt;
    }
    scrub_disk_wait_prefetch_barrier();
    if let Some(opt) = scrub_disk_try_take_client_pools() {
        return opt;
    }
    scrub_disk_load_client_pools()
}

pub fn scrub_disk_has_server_unloaded() -> bool {
    let Ok(guard) = SCRUB_DISK_STATE.lock() else {
        return false;
    };
    let Some(st) = guard.as_ref() else {
        return false;
    };
    st.pending_unloaded.is_some()
        || st.has_disk_server_unloaded
        || matches!(st.startup_server_unloaded, Some(Some(_)))
}

pub fn scrub_disk_try_take_server_unloaded_payload() -> Option<Option<DiskServerUnloadedPayload>> {
    let Ok(mut guard) = SCRUB_DISK_STATE.lock() else {
        return Some(None);
    };
    let Some(st) = guard.as_mut() else {
        return Some(None);
    };
    if let Some(u) = st.pending_unloaded.clone() {
        st.startup_server_unloaded = Some(None);
        return Some(Some((*u).clone()));
    }
    match &mut st.startup_server_unloaded {
        None => None,
        slot @ Some(_) => slot.replace(None),
    }
}

pub fn scrub_disk_take_or_load_server_unloaded(game: &Game<'_>) -> Option<UnloadedChunkJournal> {
    if let Some(opt) = scrub_disk_try_take_server_unloaded_payload() {
        return opt.map(|p| disk_to_unloaded(game, &p));
    }
    scrub_disk_wait_prefetch_barrier();
    if let Some(opt) = scrub_disk_try_take_server_unloaded_payload() {
        return opt.map(|p| disk_to_unloaded(game, &p));
    }
    scrub_disk_load_server_unloaded(game)
}

pub fn scrub_disk_list_client_segs() -> (u64, Vec<DiskClientSegMeta>) {
    let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(st) => (st.world_gen, st.index.client_segs.clone()),
        None => (0, Vec::new()),
    }
}

pub fn scrub_disk_list_server_segs() -> (u64, u64, Vec<DiskServerSegMeta>) {
    let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(st) => (
            st.world_gen,
            st.index.next_server_seg_id,
            st.index.server_segs.clone(),
        ),
        None => (0, 1, Vec::new()),
    }
}

pub fn scrub_disk_stats() -> ScrubDiskStats {
    let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
    let limit_bytes = SCRUB_DISK_LIMIT_BYTES.load(Ordering::Acquire);
    let Some(st) = guard.as_ref() else {
        return ScrubDiskStats {
            used_bytes: 0,
            raw_bytes: 0,
            limit_bytes,
            client_segments: 0,
            server_segments: 0,
            client_min_tick: None,
            client_max_tick: None,
            server_min_tick: None,
            server_max_tick: None,
        };
    };
    ScrubDiskStats {
        used_bytes: total_used_bytes_locked(st),
        raw_bytes: total_raw_bytes_locked(st),
        limit_bytes,
        client_segments: st.index.client_segs.len(),
        server_segments: st.index.server_segs.len(),
        client_min_tick: st.index.client_segs.iter().map(|s| s.min_tick).min(),
        client_max_tick: st.index.client_segs.iter().map(|s| s.max_tick).max(),
        server_min_tick: st.index.server_segs.iter().map(|s| s.min_tick).min(),
        server_max_tick: st.index.server_segs.iter().map(|s| s.max_tick).max(),
    }
}

pub fn scrub_disk_truncate_after(target_tick: i64) {
    let new_epoch = SCRUB_DISK_LRU_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    clear_thread_local_lru();
    if let Ok(mut pf) = SHARED_PREFETCH.lock() {
        pf.client_full.clear();
        pf.server_payload.clear();
        pf.epoch = new_epoch;
    }
    let (world_gen, dir, remove_paths, clip_client, clip_server, idx_after, nothing_changed) = {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_mut() else {
            return;
        };
        let mut remove_paths = Vec::new();
        let mut clip_client = Vec::new();
        let mut changed = false;
        let mut kept_c = Vec::with_capacity(st.index.client_segs.len());
        for mut s in st.index.client_segs.drain(..) {
            if s.min_tick > target_tick {
                st.pending_client.remove(&s.seg_id);
                remove_paths.push(st.dir.join(&s.filename));
                changed = true;
            } else if s.max_tick > target_tick {
                if let Some(pend) = st.pending_client.get_mut(&s.seg_id) {
                    let pair = Arc::make_mut(pend);
                    pair.0.ticks.retain(|t| t.game_time <= target_tick);
                    pair.1.frames.retain(|f| f.game_time <= target_tick);
                    pair.1.continuity.retain(|c| c.game_time <= target_tick);
                    pair.0.max_tick = pair
                        .1
                        .frames
                        .last()
                        .map(|f| f.game_time)
                        .unwrap_or(pair.0.min_tick);
                    s.frame_count = pair.1.frames.len() as u32;
                }
                s.max_tick = target_tick;
                clip_client.push((s.seg_id, s.filename.clone()));
                kept_c.push(s);
                changed = true;
            } else {
                kept_c.push(s);
            }
        }
        st.index.client_segs = kept_c;
        let mut clip_server = Vec::new();
        let mut kept_s = Vec::with_capacity(st.index.server_segs.len());
        for mut s in st.index.server_segs.drain(..) {
            if s.min_tick > target_tick {
                st.pending_server.remove(&s.seg_id);
                remove_paths.push(st.dir.join(&s.filename));
                changed = true;
            } else if s.max_tick > target_tick {
                if let Some(pend) = st.pending_server.get_mut(&s.seg_id) {
                    let pl = Arc::make_mut(pend);
                    pl.ticks.retain(|t| t.game_time <= target_tick);
                    pl.end_tick = pl.ticks.last().map(|t| t.game_time).unwrap_or(pl.start_tick);
                    s.tick_count = pl.ticks.len() as u32;
                }
                s.max_tick = target_tick;
                clip_server.push((s.seg_id, s.filename.clone()));
                kept_s.push(s);
                changed = true;
            } else {
                kept_s.push(s);
            }
        }
        st.index.server_segs = kept_s;
        if changed {
            sync_atomics_locked(st);
        }
        (
            st.world_gen,
            st.dir.clone(),
            remove_paths,
            clip_client,
            clip_server,
            st.index.clone(),
            !changed,
        )
    };
    if nothing_changed {
        return;
    }
    if clip_client.is_empty() && clip_server.is_empty() {
        let _ = writer_tx().send(DiskWriteJob::RemoveFiles(remove_paths));
        let _ = writer_tx().send(DiskWriteJob::WriteIndex {
            world_gen,
            dir,
            index: idx_after,
        });
    } else {
        let _ = writer_tx().send(DiskWriteJob::TruncateAfter {
            world_gen,
            dir,
            target_tick,
            remove_paths,
            clip_client,
            clip_server,
        });
    }
}

pub fn scrub_disk_clear_all() {
    scrub_disk_clear_inner(None);
}

pub fn scrub_disk_clear_world(world_root: &Path) {
    scrub_disk_clear_inner(Some(world_root));
}

fn scrub_disk_clear_inner(world_root: Option<&Path>) {
    scrub_disk_flush_sync();
    let new_epoch = SCRUB_DISK_LRU_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    clear_thread_local_lru();
    if let Ok(mut pf) = SHARED_PREFETCH.lock() {
        pf.client_full.clear();
        pf.server_payload.clear();
        pf.epoch = new_epoch;
    }
    let (dir, remove_paths, idx) = {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(st) = guard.as_mut() {
            let mut paths = Vec::new();
            for s in st.index.client_segs.drain(..) {
                paths.push(st.dir.join(&s.filename));
            }
            for s in st.index.server_segs.drain(..) {
                paths.push(st.dir.join(&s.filename));
            }
            paths.push(st.dir.join("c_pool.zseg"));
            paths.push(st.dir.join("s_unloaded.zseg"));
            st.pending_client.clear();
            st.pending_server.clear();
            st.pending_pools = None;
            st.pending_unloaded = None;
            st.has_disk_client_pools = false;
            st.has_disk_server_unloaded = false;
            st.startup_client_pools = Some(None);
            st.startup_server_unloaded = Some(None);
            st.pools_bytes = 0;
            st.pools_raw_bytes = 0;
            st.unloaded_bytes = 0;
            st.unloaded_raw_bytes = 0;
            st.index.meta_bytes = 0;
            sync_atomics_locked(st);
            (st.dir.clone(), paths, Some(st.index.clone()))
        } else {
            let Some(root) = world_root.filter(|p| !p.as_os_str().is_empty()) else {
                return;
            };
            let dir = scrub_disk_dir(root);
            let mut paths = vec![
                dir.join("index.bin"),
                dir.join("index.bin.tmp"),
                dir.join("c_pool.zseg"),
                dir.join("s_unloaded.zseg"),
            ];
            if let Ok(rd) = fs::read_dir(&dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.extension().is_some_and(|ext| ext == "zseg") {
                        paths.push(p);
                    }
                }
            }
            SCRUB_DISK_INDEX_REV.fetch_add(1, Ordering::AcqRel);
            SCRUB_DISK_WORLD_GEN.fetch_add(1, Ordering::AcqRel);
            (dir, paths, None)
        }
    };
    for p in remove_paths {
        let _ = fs::remove_file(p);
    }
    if let Some(idx) = idx {
        save_index_file(&dir, &idx);
    }
}

