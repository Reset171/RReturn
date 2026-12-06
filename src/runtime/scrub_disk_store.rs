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

const CLIENT_BLOCKS_LRU_CAP: usize = 256;
const CLIENT_FULL_LRU_CAP: usize = 24;
const CLIENT_DECODED_LRU_CAP: usize = 24;
const SERVER_SEG_LRU_CAP: usize = 24;
const PREFETCH_CLIENT_CAP: usize = 8;
const PREFETCH_SERVER_CAP: usize = 16;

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
        pools: Arc<DiskClientPools>,
    },
    ServerUnloaded {
        world_gen: u64,
        dir: PathBuf,
        unloaded: Arc<DiskServerUnloadedPayload>,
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
    pending_pools: Option<Arc<DiskClientPools>>,
    pending_unloaded: Option<Arc<DiskServerUnloadedPayload>>,
}

#[derive(Default)]
struct SharedPrefetchCache {
    epoch: u64,
    client_full: VecDeque<(u64, Arc<(DiskClientSegBlocks, DiskClientSegFull)>)>,
    server_payload: VecDeque<(u64, Arc<DiskServerSegPayload>)>,
}

enum PrefetchReq {
    Client(u64, Vec<u64>),
    Server(u64, Vec<u64>),
}

static SCRUB_DISK_STATE: Mutex<Option<ScrubDiskState>> = Mutex::new(None);
static SHARED_PREFETCH: Mutex<SharedPrefetchCache> = Mutex::new(SharedPrefetchCache {
    epoch: 0,
    client_full: VecDeque::new(),
    server_payload: VecDeque::new(),
});
static WRITER_TX: OnceLock<mpsc::Sender<DiskWriteJob>> = OnceLock::new();
static PREFETCH_TX: OnceLock<mpsc::Sender<PrefetchReq>> = OnceLock::new();

fn is_batchable_write_job(job: &DiskWriteJob) -> bool {
    matches!(
        job,
        DiskWriteJob::ClientSeg { .. }
            | DiskWriteJob::ServerSeg { .. }
            | DiskWriteJob::ClientPools { .. }
            | DiskWriteJob::ServerUnloaded { .. }
    )
}

enum PreparedWriteResult {
    ClientSeg {
        world_gen: u64,
        path: PathBuf,
        meta: DiskClientSegMeta,
    },
    ServerSeg {
        world_gen: u64,
        path: PathBuf,
        meta: DiskServerSegMeta,
    },
    ClientPools {
        world_gen: u64,
        comp: u64,
        raw: u64,
    },
    ServerUnloaded {
        world_gen: u64,
        comp: u64,
        raw: u64,
    },
    Skip,
}

fn prepare_write_job(job: DiskWriteJob) -> PreparedWriteResult {
    match job {
        DiskWriteJob::ClientSeg {
            world_gen,
            dir,
            mut meta,
            data,
        } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != world_gen {
                return PreparedWriteResult::Skip;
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
                PreparedWriteResult::ClientSeg {
                    world_gen,
                    path,
                    meta,
                }
            } else {
                PreparedWriteResult::Skip
            }
        }
        DiskWriteJob::ServerSeg {
            world_gen,
            dir,
            mut meta,
            payload,
        } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != world_gen {
                return PreparedWriteResult::Skip;
            }
            let path = dir.join(&meta.filename);
            if let Ok((comp, raw, crc)) =
                write_compressed_blob(&path, SCRUB_DISK_SERVER_MAGIC, &*payload)
            {
                meta.compressed_bytes = comp;
                meta.raw_bytes = raw;
                meta.crc32 = crc;
                PreparedWriteResult::ServerSeg {
                    world_gen,
                    path,
                    meta,
                }
            } else {
                PreparedWriteResult::Skip
            }
        }
        DiskWriteJob::ClientPools {
            world_gen,
            dir,
            pools,
        } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != world_gen {
                return PreparedWriteResult::Skip;
            }
            let path = dir.join("c_pool.zseg");
            if let Ok((comp, raw, _)) =
                write_compressed_blob(&path, SCRUB_DISK_POOL_MAGIC, &*pools)
            {
                PreparedWriteResult::ClientPools {
                    world_gen,
                    comp,
                    raw,
                }
            } else {
                PreparedWriteResult::Skip
            }
        }
        DiskWriteJob::ServerUnloaded {
            world_gen,
            dir,
            unloaded,
        } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != world_gen {
                return PreparedWriteResult::Skip;
            }
            let path = dir.join("s_unloaded.zseg");
            if let Ok((comp, raw, _)) =
                write_compressed_blob(&path, SCRUB_DISK_UNLOADED_MAGIC, &*unloaded)
            {
                PreparedWriteResult::ServerUnloaded {
                    world_gen,
                    comp,
                    raw,
                }
            } else {
                PreparedWriteResult::Skip
            }
        }
        _ => PreparedWriteResult::Skip,
    }
}

fn apply_prepared_batch(results: Vec<PreparedWriteResult>) {
    if results.is_empty() {
        return;
    }
    let mut to_remove: Vec<PathBuf> = Vec::new();
    let mut index_dirty = false;
    let mut save_target: Option<(PathBuf, DiskScrubIndex)> = None;
    {
        let mut guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        for res in results {
            match res {
                PreparedWriteResult::ClientSeg {
                    world_gen,
                    path,
                    meta,
                } => {
                    if let Some(st) = guard.as_mut()
                        && st.world_gen == world_gen
                    {
                        if let Some(entry) =
                            st.index.client_segs.iter_mut().find(|c| c.seg_id == meta.seg_id)
                        {
                            if entry.max_tick >= meta.max_tick {
                                st.pending_client.remove(&meta.seg_id);
                                *entry = meta;
                            } else {
                                entry.compressed_bytes = meta.compressed_bytes;
                                entry.raw_bytes = meta.raw_bytes;
                            }
                            index_dirty = true;
                        } else {
                            st.pending_client.remove(&meta.seg_id);
                            to_remove.push(path);
                        }
                    } else {
                        to_remove.push(path);
                    }
                }
                PreparedWriteResult::ServerSeg {
                    world_gen,
                    path,
                    meta,
                } => {
                    if let Some(st) = guard.as_mut()
                        && st.world_gen == world_gen
                    {
                        if let Some(entry) =
                            st.index.server_segs.iter_mut().find(|s| s.seg_id == meta.seg_id)
                        {
                            if entry.max_tick >= meta.max_tick {
                                st.pending_server.remove(&meta.seg_id);
                                *entry = meta;
                            } else {
                                entry.compressed_bytes = meta.compressed_bytes;
                                entry.raw_bytes = meta.raw_bytes;
                            }
                            index_dirty = true;
                        } else {
                            st.pending_server.remove(&meta.seg_id);
                            to_remove.push(path);
                        }
                    } else {
                        to_remove.push(path);
                    }
                }
                PreparedWriteResult::ClientPools {
                    world_gen,
                    comp,
                    raw,
                } => {
                    if let Some(st) = guard.as_mut()
                        && st.world_gen == world_gen
                    {
                        st.pools_bytes = comp;
                        st.pools_raw_bytes = raw;
                        st.pending_pools = None;
                        sync_atomics_locked(st);
                    }
                }
                PreparedWriteResult::ServerUnloaded {
                    world_gen,
                    comp,
                    raw,
                } => {
                    if let Some(st) = guard.as_mut()
                        && st.world_gen == world_gen
                    {
                        st.unloaded_bytes = comp;
                        st.unloaded_raw_bytes = raw;
                        st.pending_unloaded = None;
                        sync_atomics_locked(st);
                    }
                }
                PreparedWriteResult::Skip => {}
            }
        }
        if index_dirty
            && let Some(st) = guard.as_mut()
        {
            let evicted = enforce_budget_locked(st);
            to_remove.extend(evicted);
            sync_atomics_locked(st);
            save_target = Some((st.dir.clone(), st.index.clone()));
        }
    }
    for p in to_remove {
        let _ = fs::remove_file(p);
    }
    if let Some((dir, idx)) = save_target {
        save_index_file(&dir, &idx);
    }
}

fn run_write_batch(batch: Vec<DiskWriteJob>) {
    if batch.is_empty() {
        return;
    }
    let results = if batch.len() == 1 {
        vec![prepare_write_job(batch.into_iter().next().unwrap())]
    } else {
        let threads = std::thread::available_parallelism()
            .map(|p| p.get())
            .unwrap_or(2)
            .clamp(2, 4)
            .min(batch.len());
        let mut buckets: Vec<Vec<DiskWriteJob>> = (0..threads).map(|_| Vec::new()).collect();
        for (i, job) in batch.into_iter().enumerate() {
            buckets[i % threads].push(job);
        }
        std::thread::scope(|s| {
            let handles: Vec<_> = buckets
                .into_iter()
                .map(|bucket| {
                    s.spawn(move || {
                        bucket
                            .into_iter()
                            .map(prepare_write_job)
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            let mut merged = Vec::new();
            for h in handles {
                if let Ok(part) = h.join() {
                    merged.extend(part);
                }
            }
            merged
        })
    };
    apply_prepared_batch(results);
}

fn writer_tx() -> &'static mpsc::Sender<DiskWriteJob> {
    WRITER_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<DiskWriteJob>();
        let _ = std::thread::Builder::new()
            .name("rreturn-scrub-disk".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    if is_batchable_write_job(&first) {
                        let mut batch = Vec::with_capacity(16);
                        batch.push(first);
                        let mut trailing = None;
                        while batch.len() < 16 {
                            match rx.try_recv() {
                                Ok(next) if is_batchable_write_job(&next) => batch.push(next),
                                Ok(next) => {
                                    trailing = Some(next);
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        run_write_batch(batch);
                        if let Some(t) = trailing {
                            process_write_job(t);
                        }
                    } else {
                        process_write_job(first);
                    }
                }
            });
        tx
    })
}

fn process_prefetch_req(req: PrefetchReq) {
    let epoch = SCRUB_DISK_LRU_EPOCH.load(Ordering::Acquire);
    match req {
        PrefetchReq::Client(wg, seg_ids) => {
            for seg_id in seg_ids {
                if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != wg
                    || SCRUB_DISK_LRU_EPOCH.load(Ordering::Acquire) != epoch
                {
                    break;
                }
                let already = SHARED_PREFETCH.lock().is_ok_and(|g| {
                    g.epoch == epoch && g.client_full.iter().any(|(id, _)| *id == seg_id)
                });
                if already {
                    continue;
                }
                let path_opt = {
                    let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
                    guard.as_ref().and_then(|st| {
                        if st.world_gen != wg || st.pending_client.contains_key(&seg_id) {
                            return None;
                        }
                        st.index
                            .client_segs
                            .iter()
                            .find(|s| s.seg_id == seg_id)
                            .map(|s| (st.dir.join(&s.filename), s.max_tick))
                    })
                };
                let Some((path, max_tick)) = path_opt else {
                    continue;
                };
                if !path.is_file() {
                    continue;
                }
                if let Some(mut read) = read_client_seg_full(&path) {
                    if read.0.max_tick > max_tick {
                        read.0.ticks.retain(|t| t.game_time <= max_tick);
                        read.1.frames.retain(|f| f.game_time <= max_tick);
                        read.1.continuity.retain(|c| c.game_time <= max_tick);
                        read.0.max_tick =
                            read.1.frames.last().map(|f| f.game_time).unwrap_or(read.0.min_tick);
                    }
                    let arc = Arc::new(read);
                    if let Ok(mut g) = SHARED_PREFETCH.lock() {
                        if g.epoch != epoch {
                            g.client_full.clear();
                            g.server_payload.clear();
                            g.epoch = epoch;
                        }
                        lru_insert(&mut g.client_full, PREFETCH_CLIENT_CAP, seg_id, arc);
                    }
                }
            }
        }
        PrefetchReq::Server(wg, seg_ids) => {
            for seg_id in seg_ids {
                if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != wg
                    || SCRUB_DISK_LRU_EPOCH.load(Ordering::Acquire) != epoch
                {
                    break;
                }
                let already = SHARED_PREFETCH.lock().is_ok_and(|g| {
                    g.epoch == epoch && g.server_payload.iter().any(|(id, _)| *id == seg_id)
                });
                if already {
                    continue;
                }
                let path_opt = {
                    let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
                    guard.as_ref().and_then(|st| {
                        if st.world_gen != wg || st.pending_server.contains_key(&seg_id) {
                            return None;
                        }
                        st.index
                            .server_segs
                            .iter()
                            .find(|s| s.seg_id == seg_id)
                            .map(|s| (st.dir.join(&s.filename), s.max_tick))
                    })
                };
                let Some((path, max_tick)) = path_opt else {
                    continue;
                };
                if !path.is_file() {
                    continue;
                }
                if let Some(mut payload) =
                    read_compressed_blob::<DiskServerSegPayload>(&path, SCRUB_DISK_SERVER_MAGIC)
                {
                    if payload.end_tick > max_tick {
                        payload.ticks.retain(|t| t.game_time <= max_tick);
                        payload.end_tick = payload
                            .ticks
                            .last()
                            .map(|t| t.game_time)
                            .unwrap_or(payload.start_tick);
                    }
                    let arc = Arc::new(payload);
                    if let Ok(mut g) = SHARED_PREFETCH.lock() {
                        if g.epoch != epoch {
                            g.client_full.clear();
                            g.server_payload.clear();
                            g.epoch = epoch;
                        }
                        lru_insert(&mut g.server_payload, PREFETCH_SERVER_CAP, seg_id, arc);
                    }
                }
            }
        }
    }
}

fn prefetch_tx() -> &'static mpsc::Sender<PrefetchReq> {
    PREFETCH_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<PrefetchReq>();
        let _ = std::thread::Builder::new()
            .name("rreturn-scrub-prefetch".into())
            .spawn(move || {
                while let Ok(mut req) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        req = newer;
                    }
                    process_prefetch_req(req);
                }
            });
        tx
    })
}

pub fn scrub_disk_prefetch_client(seg_ids: &[u64]) {
    if seg_ids.is_empty() || !scrub_disk_is_open() {
        return;
    }
    let wg = SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire);
    if wg == 0 {
        return;
    }
    let _ = prefetch_tx().send(PrefetchReq::Client(wg, seg_ids.to_vec()));
}

pub fn scrub_disk_prefetch_server(seg_ids: &[u64]) {
    if seg_ids.is_empty() || !scrub_disk_is_open() {
        return;
    }
    let wg = SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire);
    if wg == 0 {
        return;
    }
    let _ = prefetch_tx().send(PrefetchReq::Server(wg, seg_ids.to_vec()));
}

fn process_write_job(job: DiskWriteJob) {
    if is_batchable_write_job(&job) {
        let res = prepare_write_job(job);
        apply_prepared_batch(vec![res]);
        return;
    }
    match job {
        DiskWriteJob::ClientSeg { .. }
        | DiskWriteJob::ServerSeg { .. }
        | DiskWriteJob::ClientPools { .. }
        | DiskWriteJob::ServerUnloaded { .. } => unreachable!(),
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

pub fn scrub_disk_spill_server_segment(game: &Game<'_>, seg: &ServerSegment) -> Option<u64> {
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
    let payload = Arc::new(server_seg_to_disk(game, seg));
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
    let (pending, path) = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.as_ref()?;
        (st.pending_unloaded.clone(), st.dir.join("s_unloaded.zseg"))
    };
    if let Some(u) = pending {
        return Some(disk_to_unloaded(game, &u));
    }
    if !path.is_file() {
        return None;
    }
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
        st.pending_pools = None;
        st.pending_unloaded = None;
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

pub fn scrub_disk_warm_client_blocks(seg_ids: &[u64]) {
    if seg_ids.len() < 2 || !scrub_disk_is_open() {
        return;
    }
    let mut missing = Vec::new();
    SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        for &sid in seg_ids {
            if c.blocks.iter().any(|(k, _)| *k == sid) || c.full.iter().any(|(k, _)| *k == sid) {
                continue;
            }
            missing.push(sid);
        }
    });
    if missing.len() < 2 {
        return;
    }
    let epoch = SCRUB_DISK_LRU_EPOCH.load(Ordering::Acquire);
    let jobs: Vec<(u64, PathBuf, i64)> = {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_ref() else {
            return;
        };
        let pf = SHARED_PREFETCH.lock().ok();
        missing
            .into_iter()
            .filter_map(|sid| {
                if st.pending_client.contains_key(&sid) {
                    return None;
                }
                if let Some(ref g) = pf
                    && g.epoch == epoch
                    && g.client_full.iter().any(|(k, _)| *k == sid)
                {
                    return None;
                }
                let meta = st.index.client_segs.iter().find(|s| s.seg_id == sid)?;
                let p = st.dir.join(&meta.filename);
                p.is_file().then_some((sid, p, meta.max_tick))
            })
            .collect()
    };
    if jobs.len() < 2 {
        return;
    }
    let decoded: Vec<(u64, Arc<DiskClientSegBlocks>)> = std::thread::scope(|s| {
        let handles: Vec<_> = jobs
            .into_iter()
            .map(|(sid, p, max_tick)| {
                s.spawn(move || {
                    let mut blocks = read_client_seg_blocks(&p)?;
                    if blocks.max_tick > max_tick {
                        blocks.ticks.retain(|t| t.game_time <= max_tick);
                        blocks.max_tick =
                            blocks.ticks.last().map(|t| t.game_time).unwrap_or(blocks.min_tick);
                    }
                    Some((sid, Arc::new(blocks)))
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
    });
    if !decoded.is_empty() {
        SCRUB_DISK_LRU.with(|c| {
            let mut c = c.borrow_mut();
            ensure_lru_epoch(&mut c);
            for (sid, b) in decoded {
                lru_insert(&mut c.blocks, CLIENT_BLOCKS_LRU_CAP, sid, b);
            }
        });
    }
}

pub fn scrub_disk_get_client_blocks(seg_id: u64) -> Option<Arc<DiskClientSegBlocks>> {
    if let Some(hit) = SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        if let Some(b) = lru_get(&mut c.blocks, seg_id) {
            return Some(b);
        }
        if let Some(f) = lru_get(&mut c.full, seg_id) {
            let b = Arc::new(f.0.clone());
            lru_insert(&mut c.blocks, CLIENT_BLOCKS_LRU_CAP, seg_id, Arc::clone(&b));
            return Some(b);
        }
        None
    }) {
        return Some(hit);
    }
    let epoch = SCRUB_DISK_LRU_EPOCH.load(Ordering::Acquire);
    if let Ok(mut pf) = SHARED_PREFETCH.lock()
        && pf.epoch == epoch
        && let Some(f) = lru_get(&mut pf.client_full, seg_id)
    {
        let b = Arc::new(f.0.clone());
        drop(pf);
        SCRUB_DISK_LRU.with(|c| {
            let mut c = c.borrow_mut();
            ensure_lru_epoch(&mut c);
            lru_insert(&mut c.full, CLIENT_FULL_LRU_CAP, seg_id, f);
            lru_insert(&mut c.blocks, CLIENT_BLOCKS_LRU_CAP, seg_id, Arc::clone(&b));
        });
        return Some(b);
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
    let epoch = SCRUB_DISK_LRU_EPOCH.load(Ordering::Acquire);
    if let Ok(mut pf) = SHARED_PREFETCH.lock()
        && pf.epoch == epoch
        && let Some(hit) = lru_get(&mut pf.client_full, seg_id)
    {
        drop(pf);
        SCRUB_DISK_LRU.with(|c| {
            let mut c = c.borrow_mut();
            ensure_lru_epoch(&mut c);
            lru_insert(&mut c.full, CLIENT_FULL_LRU_CAP, seg_id, Arc::clone(&hit));
        });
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
        let next_f = disk_to_client_frame(b, f, frames.last());
        frames.push(next_f);
    }
    let mut continuity: Vec<ClientContinuityTick> = Vec::with_capacity(full.continuity.len());
    for dc in &full.continuity {
        let next_c = disk_to_client_cont(dc, continuity.last());
        continuity.push(next_c);
    }
    let decoded = Arc::new(DecodedDiskClientSeg { frames, continuity });
    SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        lru_insert(&mut c.decoded, CLIENT_DECODED_LRU_CAP, seg_id, Arc::clone(&decoded));
    });
    Some(decoded)
}

pub fn scrub_disk_get_server_chain(
    game: &Game<'_>,
    seg_ids: &[u64],
) -> Option<Vec<Arc<ServerSegment>>> {
    if seg_ids.is_empty() {
        return Some(Vec::new());
    }
    let mut results: Vec<Option<Arc<ServerSegment>>> = vec![None; seg_ids.len()];
    let mut missing_indices: Vec<usize> = Vec::new();
    SCRUB_DISK_LRU.with(|c| {
        let mut c = c.borrow_mut();
        ensure_lru_epoch(&mut c);
        for (i, &sid) in seg_ids.iter().enumerate() {
            if let Some(hit) = lru_get(&mut c.server, sid) {
                results[i] = Some(hit);
            } else {
                missing_indices.push(i);
            }
        }
    });
    if missing_indices.is_empty() {
        return results.into_iter().collect();
    }

    let epoch = SCRUB_DISK_LRU_EPOCH.load(Ordering::Acquire);
    let mut payloads: Vec<Option<Arc<DiskServerSegPayload>>> = vec![None; missing_indices.len()];
    let mut disk_reads: Vec<(usize, u64, PathBuf, i64)> = Vec::new();
    let seed: i64;
    let mut need_flush = false;
    {
        let guard = SCRUB_DISK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.as_ref()?;
        seed = st.index.world_seed;
        let pf_guard = SHARED_PREFETCH.lock().ok();
        for (m_pos, &orig_idx) in missing_indices.iter().enumerate() {
            let sid = seg_ids[orig_idx];
            if let Some(pend) = st.pending_server.get(&sid) {
                let meta = st.index.server_segs.iter().find(|s| s.seg_id == sid);
                let max_tick = meta.map(|s| s.max_tick).unwrap_or(i64::MAX);
                if pend.end_tick > max_tick {
                    let mut copy = (**pend).clone();
                    copy.ticks.retain(|t| t.game_time <= max_tick);
                    copy.end_tick = copy.ticks.last().map(|t| t.game_time).unwrap_or(copy.start_tick);
                    payloads[m_pos] = Some(Arc::new(copy));
                } else {
                    payloads[m_pos] = Some(Arc::clone(pend));
                }
            } else if let Some(ref pf) = pf_guard
                && pf.epoch == epoch
                && let Some((_, cached)) = pf.server_payload.iter().find(|(id, _)| *id == sid)
            {
                payloads[m_pos] = Some(Arc::clone(cached));
            } else {
                let meta = st.index.server_segs.iter().find(|s| s.seg_id == sid)?;
                let path = st.dir.join(&meta.filename);
                if !path.is_file() {
                    need_flush = true;
                }
                disk_reads.push((m_pos, sid, path, meta.max_tick));
            }
        }
    }
    if need_flush {
        scrub_disk_flush_sync();
    }
    if disk_reads.len() >= 2 {
        let loaded_disk: Vec<(usize, Option<Arc<DiskServerSegPayload>>)> = std::thread::scope(|s| {
            let handles: Vec<_> = disk_reads
                .into_iter()
                .map(|(m_pos, _sid, path, max_tick)| {
                    s.spawn(move || {
                        let mut p = read_compressed_blob::<DiskServerSegPayload>(
                            &path,
                            SCRUB_DISK_SERVER_MAGIC,
                        )?;
                        if p.end_tick > max_tick {
                            p.ticks.retain(|t| t.game_time <= max_tick);
                            p.end_tick =
                                p.ticks.last().map(|t| t.game_time).unwrap_or(p.start_tick);
                        }
                        Some((m_pos, Some(Arc::new(p))))
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().ok().flatten())
                .collect()
        });
        for (m_pos, pl) in loaded_disk {
            payloads[m_pos] = pl;
        }
    } else if let Some((m_pos, _sid, path, max_tick)) = disk_reads.into_iter().next() {
        let mut p = read_compressed_blob::<DiskServerSegPayload>(&path, SCRUB_DISK_SERVER_MAGIC)?;
        if p.end_tick > max_tick {
            p.ticks.retain(|t| t.game_time <= max_tick);
            p.end_tick = p.ticks.last().map(|t| t.game_time).unwrap_or(p.start_tick);
        }
        payloads[m_pos] = Some(Arc::new(p));
    }
    for (m_pos, &orig_idx) in missing_indices.iter().enumerate() {
        let pl = payloads[m_pos].as_ref()?;
        let seg = Arc::new(disk_to_server_seg(game, pl, seed));
        let sid = seg_ids[orig_idx];
        SCRUB_DISK_LRU.with(|c| {
            let mut c = c.borrow_mut();
            ensure_lru_epoch(&mut c);
            lru_insert(&mut c.server, SERVER_SEG_LRU_CAP, sid, Arc::clone(&seg));
        });
        results[orig_idx] = Some(seg);
    }
    results.into_iter().collect()
}

pub fn scrub_disk_get_server_seg(game: &Game<'_>, seg_id: u64) -> Option<Arc<ServerSegment>> {
    scrub_disk_get_server_chain(game, &[seg_id]).and_then(|mut v| v.pop())
}
