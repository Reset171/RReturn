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


use super::scrub_disk_store::*;
use super::scrub_disk_lru::*;

pub enum DiskWriteJob {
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

pub fn writer_tx() -> &'static mpsc::Sender<DiskWriteJob> {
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
        PrefetchReq::StartupPools {
            world_gen,
            dir,
            load_client,
            load_server,
        } => {
            if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) != world_gen {
                return;
            }
            if load_client {
                let cpath = dir.join("c_pool.zseg");
                let decoded = if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) == world_gen
                    && cpath.is_file()
                {
                    read_compressed_blob::<DiskClientPools>(&cpath, SCRUB_DISK_POOL_MAGIC)
                } else {
                    None
                };
                if let Ok(mut guard) = SCRUB_DISK_STATE.lock()
                    && let Some(st) = guard.as_mut()
                    && st.world_gen == world_gen
                    && st.startup_client_pools.is_none()
                {
                    st.startup_client_pools = Some(decoded);
                }
            }
            if load_server {
                let spath = dir.join("s_unloaded.zseg");
                let decoded = if SCRUB_DISK_WORLD_GEN.load(Ordering::Acquire) == world_gen
                    && spath.is_file()
                {
                    read_compressed_blob::<DiskServerUnloadedPayload>(
                        &spath,
                        SCRUB_DISK_UNLOADED_MAGIC,
                    )
                } else {
                    None
                };
                if let Ok(mut guard) = SCRUB_DISK_STATE.lock()
                    && let Some(st) = guard.as_mut()
                    && st.world_gen == world_gen
                    && st.startup_server_unloaded.is_none()
                {
                    st.startup_server_unloaded = Some(decoded);
                }
            }
        }
        PrefetchReq::Barrier(tx) => {
            let _ = tx.send(());
        }
    }
}

fn prefetch_tx() -> &'static mpsc::Sender<PrefetchReq> {
    PREFETCH_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<PrefetchReq>();
        let _ = std::thread::Builder::new()
            .name("rreturn-scrub-prefetch".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut reqs = vec![first];
                    while let Ok(more) = rx.try_recv() {
                        reqs.push(more);
                    }
                    let last_stream_idx = reqs.iter().rposition(|r| {
                        matches!(r, PrefetchReq::Client(..) | PrefetchReq::Server(..))
                    });
                    for (idx, req) in reqs.into_iter().enumerate() {
                        if matches!(req, PrefetchReq::Client(..) | PrefetchReq::Server(..))
                            && Some(idx) != last_stream_idx
                        {
                            continue;
                        }
                        process_prefetch_req(req);
                    }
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

pub fn scrub_disk_prefetch_startup_pools(
    world_gen: u64,
    dir: PathBuf,
    load_client: bool,
    load_server: bool,
) {
    if (!load_client && !load_server) || world_gen == 0 {
        return;
    }
    let _ = prefetch_tx().send(PrefetchReq::StartupPools {
        world_gen,
        dir,
        load_client,
        load_server,
    });
}

pub fn scrub_disk_wait_prefetch_barrier() {
    let (tx, rx) = mpsc::channel();
    if prefetch_tx().send(PrefetchReq::Barrier(tx)).is_ok() {
        let _ = rx.recv();
    }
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

pub fn save_index_file(dir: &Path, index: &DiskScrubIndex) {
    let path = dir.join("index.bin");
    let _ = write_compressed_blob(&path, SCRUB_DISK_INDEX_MAGIC, index);
}

pub fn load_index_file(dir: &Path) -> Option<DiskScrubIndex> {
    let path = dir.join("index.bin");
    read_compressed_blob(&path, SCRUB_DISK_INDEX_MAGIC)
}

