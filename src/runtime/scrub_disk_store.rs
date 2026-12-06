use super::super::Game;
use super::scrub_continuity::ClientContinuityTick;
use super::scrub_disk_client_codec::*;
use super::scrub_disk_codec::*;
use super::scrub_disk_pools_codec::*;
use super::scrub_disk_server_codec::*;
use super::scrub_disk_types::*;
use super::scrub_server_journal::UnloadedChunkJournal;
use super::scrub_server_types::ServerSegment;
use super::scrub_timeline::TickHistoryFrame;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::cell::RefCell;

const CLIENT_BLOCKS_LRU_CAP: usize = 64;
const CLIENT_FULL_LRU_CAP: usize = 16;
const CLIENT_DECODED_LRU_CAP: usize = 16;
const SERVER_SEG_LRU_CAP: usize = 12;

pub static SCRUB_DISK_LIMIT_BYTES: AtomicU64 =
    AtomicU64::new(DEFAULT_SCRUB_DISK_LIMIT_MB as u64 * 1024 * 1024);
pub static SCRUB_DISK_USED_BYTES: AtomicU64 = AtomicU64::new(0);
pub static SCRUB_DISK_RAW_BYTES: AtomicU64 = AtomicU64::new(0);
pub static SCRUB_DISK_SEG_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SCRUB_DISK_CLIENT_MIN_TICK: AtomicI64 = AtomicI64::new(i64::MAX);
pub static SCRUB_DISK_SERVER_MIN_TICK: AtomicI64 = AtomicI64::new(i64::MAX);
pub static SCRUB_DISK_WORLD_GEN: AtomicU64 = AtomicU64::new(0);
pub static SCRUB_DISK_INDEX_REV: AtomicU64 = AtomicU64::new(1);
static SCRUB_DISK_ACTIVE: AtomicBool = AtomicBool::new(false);
static SCRUB_DISK_LRU_EPOCH: AtomicU64 = AtomicU64::new(1);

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

enum DiskWriteJob {
    ClientSeg {
        world_gen: u64,
        dir: PathBuf,
        meta: DiskClientSegMeta,
        data: Arc<(DiskClientSegBlocks, DiskClientSegFull)>,
    },
    ServerSeg {
        world_gen: u64,
        dir: PathBuf,
        meta: DiskServerSegMeta,
        payload: Arc<DiskServerSegPayload>,
    },
    ClientPools {
        world_gen: u64,
        dir: PathBuf,
        pools: Box<DiskClientPools>,
    },
    ServerUnloaded {
        world_gen: u64,
        dir: PathBuf,
        unloaded: Box<DiskServerUnloadedPayload>,
    },
    TruncateAfter {
        world_gen: u64,
        dir: PathBuf,
        target_tick: i64,
        remove_paths: Vec<PathBuf>,
        clip_client: Vec<(u64, String)>,
        clip_server: Vec<(u64, String)>,
    },
    RemoveFiles(Vec<PathBuf>),
    WriteIndex {
        world_gen: u64,
        dir: PathBuf,
        index: DiskScrubIndex,
    },
    Barrier(mpsc::Sender<()>),
}

struct ScrubDiskState {
    world_gen: u64,
    dir: PathBuf,
    index: DiskScrubIndex,
    pools_bytes: u64,
    pools_raw_bytes: u64,
    unloaded_bytes: u64,
    unloaded_raw_bytes: u64,
    pending_client: HashMap<u64, Arc<(DiskClientSegBlocks, DiskClientSegFull)>>,
    pending_server: HashMap<u64, Arc<DiskServerSegPayload>>,
}

static SCRUB_DISK_STATE: Mutex<Option<ScrubDiskState>> = Mutex::new(None);
static WRITER_TX: OnceLock<mpsc::Sender<DiskWriteJob>> = OnceLock::new();

fn writer_tx() -> &'static mpsc::Sender<DiskWriteJob> {
    WRITER_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<DiskWriteJob>();
        let _ = std::thread::Builder::new()
            .name("rreturn-scrub-disk".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    process_write_job(job);
                }
            });
        tx
    })
}

fn process_write_job(job: DiskWriteJob) {
    match job {
        DiskWriteJob::ClientSeg {
            world_gen,
            dir,
            mut meta,
            data,
        } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != world_gen {
                return;
            }
            let path = dir.join(&meta.filename);
            if let Ok(stats) = write_client_seg_blob(&path, &data.0, &data.1) {
                meta.compressed_bytes = stats.total_bytes;
                meta.raw_bytes = stats.raw_bytes;
                meta.block_zlib_len = stats.block_zlib_len;
                meta.block_raw_len = stats.block_raw_len;
                meta.full_zlib_len = stats.full_zlib_len;
                meta.full_raw_len = stats.full_raw_len;
                meta.crc32 = stats.crc32;
                let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(st) = guard.as_mut()
                    && st.world_gen == world_gen
                {
                    let mut remove_unindexed = false;
                    if let Some(entry) = st.index.client_segs.iter_mut().find(|c| c.seg_id == meta.seg_id) {
                        if entry.max_tick >= meta.max_tick {
                            st.pending_client.remove(&meta.seg_id);
                            *entry = meta;
                        } else {
                            entry.compressed_bytes = meta.compressed_bytes;
                            entry.raw_bytes = meta.raw_bytes;
                        }
                    } else {
                        st.pending_client.remove(&meta.seg_id);
                        remove_unindexed = true;
                    }
                    let evicted = enforce_budget_locked(st);
                    sync_atomics_locked(st);
                    let idx_snap = st.index.clone();
                    let d = st.dir.clone();
                    drop(guard);
                    if remove_unindexed {
                        let _ = fs::remove_file(&path);
                    }
                    for p in evicted {
                        let _ = fs::remove_file(p);
                    }
                    save_index_file(&d, &idx_snap);
                } else {
                    drop(guard);
                    let _ = fs::remove_file(path);
                }
            }
        }
        DiskWriteJob::ServerSeg {
            world_gen,
            dir,
            mut meta,
            payload,
        } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != world_gen {
                return;
            }
            let path = dir.join(&meta.filename);
            if let Ok((comp, raw, crc)) = write_compressed_blob(&path, SCRUB_DISK_SERVER_MAGIC, &*payload) {
                meta.compressed_bytes = comp;
                meta.raw_bytes = raw;
                meta.crc32 = crc;
                let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(st) = guard.as_mut()
                    && st.world_gen == world_gen
                {
                    let mut remove_unindexed = false;
                    if let Some(entry) = st.index.server_segs.iter_mut().find(|s| s.seg_id == meta.seg_id) {
                        if entry.max_tick >= meta.max_tick {
                            st.pending_server.remove(&meta.seg_id);
                            *entry = meta;
                        } else {
                            entry.compressed_bytes = meta.compressed_bytes;
                            entry.raw_bytes = meta.raw_bytes;
                        }
                    } else {
                        st.pending_server.remove(&meta.seg_id);
                        remove_unindexed = true;
                    }
                    let evicted = enforce_budget_locked(st);
                    sync_atomics_locked(st);
                    let idx_snap = st.index.clone();
                    let d = st.dir.clone();
                    drop(guard);
                    if remove_unindexed {
                        let _ = fs::remove_file(&path);
                    }
                    for p in evicted {
                        let _ = fs::remove_file(p);
                    }
                    save_index_file(&d, &idx_snap);
                } else {
                    drop(guard);
                    let _ = fs::remove_file(path);
                }
            }
        }
        DiskWriteJob::ClientPools { world_gen, dir, pools } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != world_gen {
                return;
            }
            let path = dir.join("c_pool.zseg");
            if let Ok((comp, raw, _)) = write_compressed_blob(&path, SCRUB_DISK_POOL_MAGIC, &*pools) {
                let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(st) = guard.as_mut()
                    && st.world_gen == world_gen
                {
                    st.pools_bytes = comp;
                    st.pools_raw_bytes = raw;
                    sync_atomics_locked(st);
                }
            }
        }
        DiskWriteJob::ServerUnloaded { world_gen, dir, unloaded } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != world_gen {
                return;
            }
            let path = dir.join("s_unloaded.zseg");
            if let Ok((comp, raw, _)) = write_compressed_blob(&path, SCRUB_DISK_UNLOADED_MAGIC, &*unloaded) {
                let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(st) = guard.as_mut()
                    && st.world_gen == world_gen
                {
                    st.unloaded_bytes = comp;
                    st.unloaded_raw_bytes = raw;
                    sync_atomics_locked(st);
                }
            }
        }
        DiskWriteJob::TruncateAfter {
            world_gen,
            dir,
            target_tick,
            remove_paths,
            clip_client,
            clip_server,
        } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != world_gen {
                return;
            }
            for p in remove_paths {
                let _ = fs::remove_file(p);
            }
            let mut client_updates = Vec::new();
            for (sid, fnm) in clip_client {
                let p = dir.join(fnm);
                if let Some((mut blocks, mut full)) = read_client_seg_full(&p) {
                    blocks.ticks.retain(|t| t.game_time <= target_tick);
                    full.frames.retain(|f| f.game_time <= target_tick);
                    full.continuity.retain(|c| c.game_time <= target_tick);
                    blocks.max_tick = full.frames.last().map(|f| f.game_time).unwrap_or(blocks.min_tick);
                    if let Ok(stats) = write_client_seg_blob(&p, &blocks, &full) {
                        client_updates.push((sid, blocks.max_tick, full.frames.len() as u32, stats));
                    }
                }
            }
            let mut server_updates = Vec::new();
            for (sid, fnm) in clip_server {
                let p = dir.join(fnm);
                if let Some(mut payload) =
                    read_compressed_blob::<DiskServerSegPayload>(&p, SCRUB_DISK_SERVER_MAGIC)
                {
                    payload.ticks.retain(|t| t.game_time <= target_tick);
                    payload.end_tick = payload
                        .ticks
                        .last()
                        .map(|t| t.game_time)
                        .unwrap_or(payload.start_tick);
                    if let Ok((comp, raw, crc)) =
                        write_compressed_blob(&p, SCRUB_DISK_SERVER_MAGIC, &payload)
                    {
                        server_updates.push((
                            sid,
                            payload.end_tick,
                            payload.ticks.len() as u32,
                            comp,
                            raw,
                            crc,
                        ));
                    }
                }
            }
            let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(st) = guard.as_mut()
                && st.world_gen == world_gen
            {
                for (sid, max_t, fcnt, stats) in client_updates {
                    st.pending_client.remove(&sid);
                    if let Some(meta) = st.index.client_segs.iter_mut().find(|c| c.seg_id == sid)
                        && meta.max_tick <= target_tick
                    {
                        meta.max_tick = max_t;
                        meta.frame_count = fcnt;
                        meta.compressed_bytes = stats.total_bytes;
                        meta.raw_bytes = stats.raw_bytes;
                        meta.block_zlib_len = stats.block_zlib_len;
                        meta.block_raw_len = stats.block_raw_len;
                        meta.full_zlib_len = stats.full_zlib_len;
                        meta.full_raw_len = stats.full_raw_len;
                        meta.crc32 = stats.crc32;
                    }
                }
                for (sid, max_t, tcnt, comp, raw, crc) in server_updates {
                    st.pending_server.remove(&sid);
                    if let Some(meta) = st.index.server_segs.iter_mut().find(|s| s.seg_id == sid)
                        && meta.max_tick <= target_tick
                    {
                        meta.max_tick = max_t;
                        meta.tick_count = tcnt;
                        meta.compressed_bytes = comp;
                        meta.raw_bytes = raw;
                        meta.crc32 = crc;
                    }
                }
                let evicted = enforce_budget_locked(st);
                sync_atomics_locked(st);
                let idx_snap = st.index.clone();
                drop(guard);
                for p in evicted {
                    let _ = fs::remove_file(p);
                }
                save_index_file(&dir, &idx_snap);
            }
        }
        DiskWriteJob::RemoveFiles(paths) => {
            for p in paths {
                let _ = fs::remove_file(p);
            }
        }
        DiskWriteJob::WriteIndex { world_gen, dir, index } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) == world_gen {
                save_index_file(&dir, &index);
            }
        }
        DiskWriteJob::Barrier(ack) => {
            let _ = ack.send(());
        }
    }
}

fn save_index_file(dir: &Path, index: &DiskScrubIndex) {
    let path = dir.join("index.bin");
    let _ = write_compressed_blob(&path, SCRUB_DISK_INDEX_MAGIC, index);
}

fn load_index_file(dir: &Path) -> Option<DiskScrubIndex> {
    let path = dir.join("index.bin");
    read_compressed_blob(&path, SCRUB_DISK_INDEX_MAGIC)
}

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

fn sync_atomics_locked(st: &ScrubDiskState) {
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

fn enforce_budget_locked(st: &mut ScrubDiskState) -> Vec<PathBuf> {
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
    scrub_disk_flush_sync();
    clear_thread_local_lru();
    SCRUB_DISK_LRU_EPOCH.fetch_add(1, Ordering::AcqRel);
    let dir = scrub_disk_dir(world_root);
    let _ = fs::create_dir_all(&dir);
    SCRUB_DISK_ACTIVE.store(false, Ordering::Release);
    let world_gen = SCRUB_DISK_WORLD_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let mut index = load_index_file(&dir).unwrap_or_else(|| DiskScrubIndex {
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
    }
    let mut to_remove = Vec::new();
    index.client_segs.retain(|s| {
        let p = dir.join(&s.filename);
        let keep = p.is_file() && s.min_tick <= game_time;
        if !keep && p.is_file() {
            to_remove.push(p);
        }
        keep
    });
    index.server_segs.retain(|s| {
        let p = dir.join(&s.filename);
        let keep = p.is_file() && s.min_tick <= game_time;
        if !keep && p.is_file() {
            to_remove.push(p);
        }
        keep
    });
    // Ensure oldest remaining server segment starts on a valid keyframe.
    if let Some(first_kf) = index.server_segs.iter().position(|s| s.is_keyframe)
        && first_kf > 0
    {
        for old in index.server_segs.drain(0..first_kf) {
            to_remove.push(dir.join(&old.filename));
        }
    } else if index.server_segs.first().is_some_and(|s| !s.is_keyframe) {
        for old in index.server_segs.drain(..) {
            to_remove.push(dir.join(&old.filename));
        }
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
    };
    let evicted = enforce_budget_locked(&mut st);
    for p in evicted {
        let _ = fs::remove_file(p);
    }
    save_index_file(&st.dir, &st.index);
    st.index.meta_bytes = fs::metadata(dir.join("index.bin")).map(|m| m.len()).unwrap_or(0);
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
}

pub fn scrub_disk_close_world() {
    scrub_disk_flush_sync();
    clear_thread_local_lru();
    SCRUB_DISK_LRU_EPOCH.fetch_add(1, Ordering::AcqRel);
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

pub fn scrub_disk_spill_server_segment(game: &Game<'_>, seg: &ServerSegment) -> Option<u64> {
    let payload = Arc::new(server_seg_to_disk(game, seg));
    let min_tick = seg.start_tick;
    let max_tick = seg.end_tick;
    let tick_count = seg.ticks.len() as u32;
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
    let (world_gen, dir) = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_ref() else {
            return;
        };
        (st.world_gen, st.dir.clone())
    };
    let _ = writer_tx().send(DiskWriteJob::ClientPools {
        world_gen,
        dir,
        pools: Box::new(pools),
    });
}

pub fn scrub_disk_save_server_unloaded(game: &Game<'_>, u: &UnloadedChunkJournal) {
    let payload = unloaded_to_disk(game, u);
    let (world_gen, dir) = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_ref() else {
            return;
        };
        (st.world_gen, st.dir.clone())
    };
    let _ = writer_tx().send(DiskWriteJob::ServerUnloaded {
        world_gen,
        dir,
        unloaded: Box::new(payload),
    });
}

pub fn scrub_disk_load_client_pools() -> Option<DiskClientPools> {
    let path = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref()?.dir.join("c_pool.zseg")
    };
    read_compressed_blob(&path, SCRUB_DISK_POOL_MAGIC)
}

pub fn scrub_disk_load_server_unloaded(game: &Game<'_>) -> Option<UnloadedChunkJournal> {
    scrub_disk_flush_sync();
    let path = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref()?.dir.join("s_unloaded.zseg")
    };
    let payload: DiskServerUnloadedPayload =
        read_compressed_blob(&path, SCRUB_DISK_UNLOADED_MAGIC)?;
    Some(disk_to_unloaded(game, &payload))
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
    SCRUB_DISK_LRU_EPOCH.fetch_add(1, Ordering::AcqRel);
    clear_thread_local_lru();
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
    scrub_disk_flush_sync();
    SCRUB_DISK_LRU_EPOCH.fetch_add(1, Ordering::AcqRel);
    clear_thread_local_lru();
    let (dir, remove_paths, idx) = {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_mut() else {
            return;
        };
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
        st.pools_bytes = 0;
        st.pools_raw_bytes = 0;
        st.unloaded_bytes = 0;
        st.unloaded_raw_bytes = 0;
        st.index.meta_bytes = 0;
        sync_atomics_locked(st);
        (st.dir.clone(), paths, st.index.clone())
    };
    for p in remove_paths {
        let _ = fs::remove_file(p);
    }
    save_index_file(&dir, &idx);
}

#[derive(Default)]
struct ThreadLruCache {
    epoch: u64,
    blocks: VecDeque<(u64, Arc<DiskClientSegBlocks>)>,
    full: VecDeque<(u64, Arc<(DiskClientSegBlocks, DiskClientSegFull)>)>,
    decoded: VecDeque<(u64, Arc<DecodedDiskClientSeg>)>,
    server: VecDeque<(u64, Arc<ServerSegment>)>,
}

thread_local! {
    static SCRUB_DISK_LRU: RefCell<ThreadLruCache> = RefCell::new(ThreadLruCache::default());
}

fn ensure_lru_epoch(c: &mut ThreadLruCache) {
    let cur = SCRUB_DISK_LRU_EPOCH.load(Ordering::Acquire);
    if c.epoch != cur {
        c.blocks.clear();
        c.full.clear();
        c.decoded.clear();
        c.server.clear();
        c.epoch = cur;
    }
}

fn clear_thread_local_lru() {
    SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        c.blocks.clear();
        c.full.clear();
        c.decoded.clear();
        c.server.clear();
        c.epoch = SCRUB_DISK_LRU_EPOCH.load(Ordering::Acquire);
    });
}

fn lru_get<T>(q: &mut VecDeque<(u64, Arc<T>)>, id: u64) -> Option<Arc<T>> {
    let pos = q.iter().position(|(k, _)| *k == id)?;
    let (_, val) = q.remove(pos)?;
    q.push_back((id, Arc::clone(&val)));
    Some(val)
}

fn lru_insert<T>(q: &mut VecDeque<(u64, Arc<T>)>, cap: usize, id: u64, val: Arc<T>) {
    if let Some(pos) = q.iter().position(|(k, _)| *k == id) {
        q.remove(pos);
    }
    while q.len() >= cap {
        q.pop_front();
    }
    q.push_back((id, val));
}

pub fn scrub_disk_get_client_blocks(seg_id: u64) -> Option<Arc<DiskClientSegBlocks>> {
    if let Some(hit) = SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        lru_get(&mut c.blocks, seg_id)
    }) {
        return Some(hit);
    }
    let (pending, path, max_tick) = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.as_ref()?;
        let p = st.pending_client.get(&seg_id).cloned();
        let meta = st.index.client_segs.iter().find(|s| s.seg_id == seg_id);
        (p, meta.map(|s| st.dir.join(&s.filename)), meta.map(|s| s.max_tick).unwrap_or(i64::MAX))
    };
    let mut blocks = if let Some(pend) = pending {
        pend.0.clone()
    } else {
        let p = path?;
        if !p.is_file() {
            scrub_disk_flush_sync();
        }
        read_client_seg_blocks(&p)?
    };
    if blocks.max_tick > max_tick {
        blocks.ticks.retain(|t| t.game_time <= max_tick);
        blocks.max_tick = blocks.ticks.last().map(|t| t.game_time).unwrap_or(blocks.min_tick);
    }
    let blocks = Arc::new(blocks);
    SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        lru_insert(&mut c.blocks, CLIENT_BLOCKS_LRU_CAP, seg_id, Arc::clone(&blocks));
    });
    Some(blocks)
}

pub fn scrub_disk_get_client_full(seg_id: u64) -> Option<Arc<(DiskClientSegBlocks, DiskClientSegFull)>> {
    if let Some(hit) = SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        lru_get(&mut c.full, seg_id)
    }) {
        return Some(hit);
    }
    let (pending, path, max_tick) = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.as_ref()?;
        let p = st.pending_client.get(&seg_id).cloned();
        let meta = st.index.client_segs.iter().find(|s| s.seg_id == seg_id);
        (p, meta.map(|s| st.dir.join(&s.filename)), meta.map(|s| s.max_tick).unwrap_or(i64::MAX))
    };
    let full = if let Some(pend) = pending {
        if pend.0.max_tick > max_tick {
            let mut copy = (*pend).clone();
            copy.0.ticks.retain(|t| t.game_time <= max_tick);
            copy.1.frames.retain(|f| f.game_time <= max_tick);
            copy.1.continuity.retain(|c| c.game_time <= max_tick);
            copy.0.max_tick = copy.1.frames.last().map(|f| f.game_time).unwrap_or(copy.0.min_tick);
            Arc::new(copy)
        } else {
            pend
        }
    } else {
        let p = path?;
        if !p.is_file() {
            scrub_disk_flush_sync();
        }
        let mut read = read_client_seg_full(&p)?;
        if read.0.max_tick > max_tick {
            read.0.ticks.retain(|t| t.game_time <= max_tick);
            read.1.frames.retain(|f| f.game_time <= max_tick);
            read.1.continuity.retain(|c| c.game_time <= max_tick);
            read.0.max_tick = read.1.frames.last().map(|f| f.game_time).unwrap_or(read.0.min_tick);
        }
        Arc::new(read)
    };
    SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        lru_insert(&mut c.full, CLIENT_FULL_LRU_CAP, seg_id, Arc::clone(&full));
    });
    Some(full)
}

pub fn scrub_disk_get_client_decoded(seg_id: u64) -> Option<Arc<DecodedDiskClientSeg>> {
    if let Some(hit) = SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        lru_get(&mut c.decoded, seg_id)
    }) {
        return Some(hit);
    }
    let raw = scrub_disk_get_client_full(seg_id)?;
    let (blocks, full) = &*raw;
    let mut frames = Vec::with_capacity(full.frames.len());
    for (b, f) in blocks.ticks.iter().zip(full.frames.iter()) {
        frames.push(disk_to_client_frame(b, f));
    }
    let continuity: Vec<ClientContinuityTick> =
        full.continuity.iter().map(disk_to_client_cont).collect();
    let decoded = Arc::new(DecodedDiskClientSeg { frames, continuity });
    SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        lru_insert(&mut c.decoded, CLIENT_DECODED_LRU_CAP, seg_id, Arc::clone(&decoded));
    });
    Some(decoded)
}

pub fn scrub_disk_get_server_seg(game: &Game<'_>, seg_id: u64) -> Option<Arc<ServerSegment>> {
    if let Some(hit) = SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        lru_get(&mut c.server, seg_id)
    }) {
        return Some(hit);
    }
    let (pending, path, max_tick, seed) = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.as_ref()?;
        let p = st.pending_server.get(&seg_id).cloned();
        let meta = st.index.server_segs.iter().find(|s| s.seg_id == seg_id);
        (
            p,
            meta.map(|s| st.dir.join(&s.filename)),
            meta.map(|s| s.max_tick).unwrap_or(i64::MAX),
            st.index.world_seed,
        )
    };
    let seg = if let Some(pend) = pending {
        if pend.end_tick > max_tick {
            let mut copy = (*pend).clone();
            copy.ticks.retain(|t| t.game_time <= max_tick);
            copy.end_tick = copy.ticks.last().map(|t| t.game_time).unwrap_or(copy.start_tick);
            Arc::new(disk_to_server_seg(game, &copy, seed))
        } else {
            Arc::new(disk_to_server_seg(game, &pend, seed))
        }
    } else {
        let p = path?;
        if !p.is_file() {
            scrub_disk_flush_sync();
        }
        let mut payload = read_compressed_blob::<DiskServerSegPayload>(&p, SCRUB_DISK_SERVER_MAGIC)?;
        if payload.end_tick > max_tick {
            payload.ticks.retain(|t| t.game_time <= max_tick);
            payload.end_tick = payload
                .ticks
                .last()
                .map(|t| t.game_time)
                .unwrap_or(payload.start_tick);
        }
        Arc::new(disk_to_server_seg(game, &payload, seed))
    };
    SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        lru_insert(&mut c.server, SERVER_SEG_LRU_CAP, seg_id, Arc::clone(&seg));
    });
    Some(seg)
}
