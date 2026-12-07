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
use super::scrub_disk_workers::*;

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

pub fn clear_thread_local_lru() {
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

pub fn lru_insert<T>(q: &mut VecDeque<(u64, Arc<T>)>, cap: usize, id: u64, val: Arc<T>) {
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
