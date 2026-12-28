use super::super::{Dim, Game};
use super::disk_schema::DiskChunkTicksEntry;
use super::hydration_chunks::decode_chunk_ticks_bin;
use super::persistence::encode_chunk_ticks_entry;
use super::rrbin::{rrbin_decode, rrbin_encode};
use super::rrtl::{RrtlBlob, rrtl_decode_blob_raw};
use super::scrub_disk_codec::{
    DiskSectionPoolEncoder, decode_section_pool_parallel, disk_to_pooled_chunk, pack_tag_bytes,
    pooled_chunk_to_disk, reuse_or_wrap_decoded_chunk, unpack_tag_bytes,
};
use super::scrub_disk_server_entities::{decode_be_from_disk, encode_be_for_disk};
use super::scrub_disk_types::{DiskPooledChunk, DiskSectionData};
use super::scrub_server_types::{ChunkRuntimeMeta, ServerSegment};
use horizon_client::{chunk::Chunk, containers::BlockEntity, fast_hash::FxHashMap};
use horizon_core::{nbt::Tag, ticks::ChunkTicks};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SealedHeaderPayload {
    pub section_pool: Vec<DiskSectionData>,
    pub header_chunks: Vec<(u16, Vec<((i32, i32), DiskPooledChunk)>)>,
    pub header_chunk_block_ticks: Vec<(u16, Vec<DiskChunkTicksEntry>)>,
    pub header_chunk_fluid_ticks: Vec<(u16, Vec<DiskChunkTicksEntry>)>,
    pub header_block_entities: Vec<(u16, Vec<([i32; 3], String, Vec<u8>)>)>,
    pub header_persist_raw: Vec<(u16, Vec<(u32, Vec<u8>)>)>,
    pub header_persist_uuids: Vec<(u16, Vec<(u32, [i32; 4])>)>,
    pub header_inhabited: Vec<(u16, Vec<((i32, i32), i64)>)>,
}

pub struct DecodedSegHeader {
    pub chunks: HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>>,
    pub chunk_ticks: HashMap<Dim, HashMap<(i32, i32), Arc<(ChunkTicks, ChunkTicks)>>>,
    pub block_entities: HashMap<Dim, HashMap<(i32, i32, i32), Arc<BlockEntity>>>,
    pub persist_raw: HashMap<Dim, HashMap<u32, Arc<Tag>>>,
    pub persist_uuids: HashMap<Dim, HashMap<u32, [i32; 4]>>,
    pub inhabited: HashMap<Dim, FxHashMap<(i32, i32), i64>>,
}

fn seg_dim_idx(dim_table: &mut Vec<Dim>, dim: Dim) -> u16 {
    match dim_table.iter().position(|d| *d == dim) {
        Some(i) => i as u16,
        None => {
            let i = dim_table.len() as u16;
            dim_table.push(dim);
            i
        }
    }
}

enum SealedHeaderSlot {
    Encoding(Option<Arc<SealedHeaderPayload>>),
    Ready(RrtlBlob),
}

#[derive(Clone)]
pub struct SealedHeaderHandle {
    inner: Arc<(std::sync::Mutex<SealedHeaderSlot>, std::sync::Condvar)>,
    ram_len: Arc<std::sync::atomic::AtomicUsize>,
    raw_len: Arc<std::sync::atomic::AtomicUsize>,
}

impl SealedHeaderHandle {
    pub fn empty() -> Self {
        let blob = RrtlBlob::RamZlib {
            data: Vec::new(),
            raw_len: 0,
        };
        Self {
            inner: Arc::new((
                std::sync::Mutex::new(SealedHeaderSlot::Ready(blob)),
                std::sync::Condvar::new(),
            )),
            ram_len: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            raw_len: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    pub fn spawn_zlib(payload: SealedHeaderPayload) -> Self {
        let arc_payload = Arc::new(payload);
        let inner = Arc::new((
            std::sync::Mutex::new(SealedHeaderSlot::Encoding(Some(Arc::clone(&arc_payload)))),
            std::sync::Condvar::new(),
        ));
        let ram_len = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let raw_len = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let inner_bg = Arc::clone(&inner);
        let ram_bg = Arc::clone(&ram_len);
        let raw_bg = Arc::clone(&raw_len);
        let spawn_res = std::thread::Builder::new()
            .name("rreturn-hdr-zlib".to_owned())
            .spawn(move || {
                let blob = match rrbin_encode(arc_payload.as_ref()) {
                    Ok(raw) => {
                        let rl = raw.len();
                        let data = horizon_world::compression::Compression::Zlib
                            .encode(&raw)
                            .unwrap_or(raw);
                        ram_bg.store(data.len(), std::sync::atomic::Ordering::Release);
                        raw_bg.store(rl, std::sync::atomic::Ordering::Release);
                        RrtlBlob::RamZlib { data, raw_len: rl }
                    }
                    Err(_) => RrtlBlob::RamZlib {
                        data: Vec::new(),
                        raw_len: 0,
                    },
                };
                drop(arc_payload);
                if let Ok(mut guard) = inner_bg.0.lock() {
                    *guard = SealedHeaderSlot::Ready(blob);
                }
                inner_bg.1.notify_all();
                horizon_threads::release_free_memory();
            });
        if spawn_res.is_err() {
            if let Ok(mut guard) = inner.0.lock()
                && let SealedHeaderSlot::Encoding(opt) = &mut *guard
                && let Some(p) = opt.take()
                && let Ok(raw) = rrbin_encode(p.as_ref())
            {
                let rl = raw.len();
                let data = horizon_world::compression::Compression::Zlib
                    .encode(&raw)
                    .unwrap_or(raw);
                ram_len.store(data.len(), std::sync::atomic::Ordering::Release);
                raw_len.store(rl, std::sync::atomic::Ordering::Release);
                *guard = SealedHeaderSlot::Ready(RrtlBlob::RamZlib { data, raw_len: rl });
            }
        }
        Self {
            inner,
            ram_len,
            raw_len,
        }
    }

    pub fn ram_bytes(&self) -> usize {
        self.ram_len.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn raw_bytes(&self) -> usize {
        self.raw_len.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn decode_payload(&self) -> Option<SealedHeaderPayload> {
        let blob = {
            let guard = self.inner.0.lock().ok()?;
            match &*guard {
                SealedHeaderSlot::Encoding(Some(arc)) => return Some((**arc).clone()),
                SealedHeaderSlot::Encoding(None) => return None,
                SealedHeaderSlot::Ready(b) => b.clone(),
            }
        };
        decode_segment_header_payload(&blob)
    }
}

pub fn seal_segment_header(seg: &mut ServerSegment, game: &Game<'_>) {
    if !seg.is_keyframe || seg.sealed_header.is_some() || seg.sealed_world_deltas.is_none() {
        return;
    }
    if seg.header_chunks.is_empty()
        && seg.header_chunk_ticks.is_empty()
        && seg.header_block_entities.is_empty()
        && seg.header_persist_raw.is_empty()
        && seg.header_persist_uuids.is_empty()
        && seg.header_inhabited.is_empty()
    {
        seg.sealed_header = Some(SealedHeaderHandle::empty());
        return;
    }

    let facts = game.res.facts();
    let mut sec_pool = DiskSectionPoolEncoder::default();

    let mut header_chunks = Vec::with_capacity(seg.header_chunks.len());
    let mut header_chunk_meta: HashMap<Dim, FxHashMap<(i32, i32), ChunkRuntimeMeta>> =
        HashMap::new();
    for (&dim, map) in &seg.header_chunks {
        let d_idx = seg_dim_idx(&mut seg.dim_table, dim);
        let mut entries = Vec::with_capacity(map.len());
        let mut meta_map = FxHashMap::default();
        for (&pos, ch) in map.iter() {
            if let Some(meta) = ChunkRuntimeMeta::capture_if_non_empty(ch) {
                meta_map.insert(pos, meta);
            }
            entries.push((pos, pooled_chunk_to_disk(ch, &mut sec_pool)));
        }
        if !meta_map.is_empty() {
            header_chunk_meta.insert(dim, meta_map);
        }
        header_chunks.push((d_idx, entries));
    }
    seg.header_chunk_meta = header_chunk_meta;

    let mut header_chunk_block_ticks = Vec::new();
    let mut header_chunk_fluid_ticks = Vec::new();
    for (&dim, map) in &seg.header_chunk_ticks {
        let d_idx = seg_dim_idx(&mut seg.dim_table, dim);
        let mut b_entries = Vec::new();
        let mut f_entries = Vec::new();
        for (&(cx, cz), pair) in map.iter() {
            if let Some(bt) = encode_chunk_ticks_entry(cx, cz, &pair.0, seg.start_tick) {
                b_entries.push(bt);
            }
            if let Some(ft) = encode_chunk_ticks_entry(cx, cz, &pair.1, seg.start_tick) {
                f_entries.push(ft);
            }
        }
        if !b_entries.is_empty() {
            header_chunk_block_ticks.push((d_idx, b_entries));
        }
        if !f_entries.is_empty() {
            header_chunk_fluid_ticks.push((d_idx, f_entries));
        }
    }

    // Keep live `header_block_entities` in RAM keyframes (just like `header_mobs`) so
    // non-NBT runtime fields on CreakingHeart/TrialSpawner/Sculk/Beacon/Spawner/Sign/Jukebox
    // survive segment sealing with zero precision loss.
    let header_block_entities: Vec<(u16, Vec<([i32; 3], String, Vec<u8>)>)> = Vec::new();
    let _ = facts;

    let mut header_persist_raw = Vec::with_capacity(seg.header_persist_raw.len());
    for (&dim, map) in &seg.header_persist_raw {
        let d_idx = seg_dim_idx(&mut seg.dim_table, dim);
        header_persist_raw.push((
            d_idx,
            map.iter().map(|(&id, t)| (id, pack_tag_bytes(t))).collect(),
        ));
    }

    let mut header_persist_uuids = Vec::with_capacity(seg.header_persist_uuids.len());
    for (&dim, map) in &seg.header_persist_uuids {
        let d_idx = seg_dim_idx(&mut seg.dim_table, dim);
        header_persist_uuids.push((d_idx, map.iter().map(|(&id, &u)| (id, u)).collect()));
    }

    let mut header_inhabited = Vec::with_capacity(seg.header_inhabited.len());
    for (&dim, map) in &seg.header_inhabited {
        let d_idx = seg_dim_idx(&mut seg.dim_table, dim);
        header_inhabited.push((d_idx, map.iter().map(|(&k, &v)| (k, v)).collect()));
    }

    let payload = SealedHeaderPayload {
        section_pool: sec_pool.pool,
        header_chunks,
        header_chunk_block_ticks,
        header_chunk_fluid_ticks,
        header_block_entities,
        header_persist_raw,
        header_persist_uuids,
        header_inhabited,
    };
    seg.sealed_header = Some(SealedHeaderHandle::spawn_zlib(payload));
    seg.header_chunks.clear();
    seg.header_chunks.shrink_to_fit();
    seg.header_chunk_ticks.clear();
    seg.header_chunk_ticks.shrink_to_fit();
    seg.header_persist_raw.clear();
    seg.header_persist_raw.shrink_to_fit();
    seg.header_persist_uuids.clear();
    seg.header_persist_uuids.shrink_to_fit();
    seg.header_inhabited.clear();
    seg.header_inhabited.shrink_to_fit();
}

pub fn decode_segment_header_payload(blob: &RrtlBlob) -> Option<SealedHeaderPayload> {
    if blob.raw_bytes() == 0 {
        return None;
    }
    let raw = rrtl_decode_blob_raw(blob)?;
    rrbin_decode(&raw).ok()
}

pub fn decode_segment_header(seg: &ServerSegment) -> DecodedSegHeader {
    decode_segment_header_with_game(seg, None)
}

pub fn decode_segment_header_with_game(
    seg: &ServerSegment,
    game: Option<&Game<'_>>,
) -> DecodedSegHeader {
    if let Some(handle) = &seg.sealed_header
        && let Some(p) = handle.decode_payload()
    {
        let sec_pool = decode_section_pool_parallel(&p.section_pool);
        let mut chunks = HashMap::with_capacity(p.header_chunks.len());
        for (d_idx, list) in &p.header_chunks {
            if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
                let meta_map = seg.header_chunk_meta.get(&dim);
                let live_map = game.and_then(|g| {
                    if g.dim == dim {
                        Some(&g.world.chunks)
                    } else {
                        g.levels.parked.get(&dim).map(|pk| &pk.world.chunks)
                    }
                });
                let mut map = FxHashMap::default();
                for (pos, pc) in list {
                    if let Some(mut ch) = disk_to_pooled_chunk(pc, &sec_pool) {
                        if let Some(meta) = meta_map.and_then(|m| m.get(pos)) {
                            meta.apply_to(&mut ch);
                        }
                        let live_opt = live_map.and_then(|m| m.get(pos));
                        map.insert(*pos, reuse_or_wrap_decoded_chunk(ch, live_opt));
                    }
                }
                chunks.insert(dim, map);
            }
        }
        let mut chunk_ticks: HashMap<Dim, HashMap<(i32, i32), Arc<(ChunkTicks, ChunkTicks)>>> =
            HashMap::new();
        for (d_idx, bt_list) in &p.header_chunk_block_ticks {
            if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
                let entry = chunk_ticks.entry(dim).or_default();
                for (pos, bt) in decode_chunk_ticks_bin(bt_list) {
                    entry.insert(pos, Arc::new((bt, ChunkTicks::default())));
                }
            }
        }
        for (d_idx, ft_list) in &p.header_chunk_fluid_ticks {
            if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
                let entry = chunk_ticks.entry(dim).or_default();
                for (pos, ft) in decode_chunk_ticks_bin(ft_list) {
                    if let Some(existing) = entry.get_mut(&pos) {
                        let mut pair = (**existing).clone();
                        pair.1 = ft;
                        *existing = Arc::new(pair);
                    } else {
                        entry.insert(pos, Arc::new((ChunkTicks::default(), ft)));
                    }
                }
            }
        }
        let mut block_entities = if !seg.header_block_entities.is_empty() {
            seg.header_block_entities
                .iter()
                .map(|(&d, m)| (d, (**m).clone()))
                .collect()
        } else {
            let mut bes = HashMap::with_capacity(p.header_block_entities.len());
            for (d_idx, list) in &p.header_block_entities {
                if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
                    let mut map = HashMap::new();
                    for &(pos, ref bn, ref bytes) in list {
                        if let Some((_, be)) = decode_be_from_disk(bn, bytes) {
                            map.insert((pos[0], pos[1], pos[2]), Arc::new(be));
                        }
                    }
                    bes.insert(dim, map);
                }
            }
            bes
        };
        let _ = &mut block_entities;
        let mut persist_raw = HashMap::with_capacity(p.header_persist_raw.len());
        for (d_idx, list) in &p.header_persist_raw {
            if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
                let map = list
                    .iter()
                    .filter_map(|(id, bytes)| unpack_tag_bytes(bytes).map(|t| (*id, Arc::new(t))))
                    .collect();
                persist_raw.insert(dim, map);
            }
        }
        let mut persist_uuids = HashMap::with_capacity(p.header_persist_uuids.len());
        for (d_idx, list) in &p.header_persist_uuids {
            if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
                persist_uuids.insert(dim, list.iter().copied().collect());
            }
        }
        let mut inhabited = HashMap::with_capacity(p.header_inhabited.len());
        for (d_idx, list) in &p.header_inhabited {
            if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
                inhabited.insert(dim, list.iter().copied().collect());
            }
        }
        return DecodedSegHeader {
            chunks,
            chunk_ticks,
            block_entities,
            persist_raw,
            persist_uuids,
            inhabited,
        };
    }

    DecodedSegHeader {
        chunks: seg
            .header_chunks
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect(),
        chunk_ticks: seg
            .header_chunk_ticks
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect(),
        block_entities: seg
            .header_block_entities
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect(),
        persist_raw: seg
            .header_persist_raw
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect(),
        persist_uuids: seg
            .header_persist_uuids
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect(),
        inhabited: seg
            .header_inhabited
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect(),
    }
}

pub fn decode_segment_header_chunks(
    seg: &ServerSegment,
) -> HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>> {
    if !seg.header_chunks.is_empty() {
        return seg
            .header_chunks
            .iter()
            .map(|(&d, m)| (d, (**m).clone()))
            .collect();
    }
    let Some(handle) = &seg.sealed_header else {
        return HashMap::new();
    };
    let Some(p) = handle.decode_payload() else {
        return HashMap::new();
    };
    let sec_pool = decode_section_pool_parallel(&p.section_pool);
    let mut chunks = HashMap::with_capacity(p.header_chunks.len());
    for (d_idx, list) in &p.header_chunks {
        if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
            let meta_map = seg.header_chunk_meta.get(&dim);
            let mut map = FxHashMap::default();
            for (pos, pc) in list {
                if let Some(mut ch) = disk_to_pooled_chunk(pc, &sec_pool) {
                    if let Some(meta) = meta_map.and_then(|m| m.get(pos)) {
                        meta.apply_to(&mut ch);
                    }
                    map.insert(*pos, Arc::new(ch));
                }
            }
            chunks.insert(dim, map);
        }
    }
    chunks
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SealedBaselineBlob {
    section_pool: Vec<DiskSectionData>,
    entry: DiskUnloadedEntry,
}

pub fn seal_chunk_baseline(
    game: &Game<'_>,
    dim: Dim,
    cx: i32,
    cz: i32,
    b: &mut ChunkBaseline,
) -> bool {
    let BaselineData::Live {
        chunk,
        block_entities,
        block_names,
        entities,
    } = &b.data
    else {
        return false;
    };
    let facts = game.res.facts();
    let mut sec_pool = DiskSectionPoolEncoder::default();
    let be_list = block_entities
        .iter()
        .map(|&(pos, ref be)| {
            let bn = if pos.1 == horizon_gameplay::minecarts::CART_KEY_Y {
                "minecraft:chest"
            } else {
                facts
                    .get(chunk.block(pos.0 & 15, pos.1, pos.2 & 15))
                    .name
                    .as_ref()
            };
            encode_be_for_disk(pos, be, bn)
        })
        .collect();
    let entry = DiskUnloadedEntry {
        dim: dim.id().to_owned(),
        cx,
        cz,
        tick: b.first_seen_tick,
        chunk: pooled_chunk_to_disk(chunk, &mut sec_pool),
        block_entities: be_list,
        block_names: block_names
            .iter()
            .map(|((x, y, z), t)| ([*x, *y, *z], pack_tag_bytes(t)))
            .collect(),
        entities: entities_bundle_to_disk(game, entities),
    };
    let blob = SealedBaselineBlob {
        section_pool: sec_pool.pool,
        entry,
    };
    if let Ok(raw) = rrbin_encode(&blob)
        && let Ok(zlib) = horizon_world::compression::Compression::Zlib.encode(&raw)
    {
        b.data = BaselineData::Sealed(Arc::new(zlib));
        return true;
    }
    false
}

pub fn unpack_chunk_baseline(
    game: &Game<'_>,
    b: &ChunkBaseline,
) -> Option<(
    Arc<Chunk>,
    Vec<((i32, i32, i32), BlockEntity)>,
    Vec<((i32, i32, i32), Tag)>,
    UnloadedChunkEntities,
)> {
    match &b.data {
        BaselineData::Live {
            chunk,
            block_entities,
            block_names,
            entities,
        } => Some((
            Arc::clone(chunk),
            block_entities.clone(),
            block_names.clone(),
            entities.clone(),
        )),
        BaselineData::Sealed(zlib) => {
            let raw = horizon_world::compression::Compression::Zlib
                .decode(zlib, 64 * 1024 * 1024)
                .ok()?;
            let blob: SealedBaselineBlob = rrbin_decode(&raw).ok()?;
            let sec_pool = decode_section_pool_parallel(&blob.section_pool);
            let ch = disk_to_pooled_chunk(&blob.entry.chunk, &sec_pool)?;
            let bes = blob
                .entry
                .block_entities
                .iter()
                .filter_map(|(_, bn, bytes)| decode_be_from_disk(bn, bytes))
                .collect();
            let bnames = blob
                .entry
                .block_names
                .iter()
                .filter_map(|(p, bytes)| unpack_tag_bytes(bytes).map(|t| ((p[0], p[1], p[2]), t)))
                .collect();
            let ents = disk_to_unloaded_entities(game, &blob.entry.entities);
            Some((Arc::new(ch), bes, bnames, ents))
        }
    }
}

pub fn seal_unloaded_baselines_batch(
    unloaded: &mut UnloadedChunkJournal,
    game: &Game<'_>,
    budget: usize,
) {
    let mut sealed = 0usize;
    let keys: Vec<(Dim, i32, i32)> = unloaded
        .baselines
        .iter()
        .filter_map(|(&k, b)| match &b.data {
            BaselineData::Live {
                chunk,
                block_entities,
                entities,
                ..
            } => {
                let diverged = unloaded
                    .last_seen_chunks
                    .get(&k)
                    .is_none_or(|ls| !Arc::ptr_eq(ls, chunk));
                let heavy = !entities.mobs.is_empty()
                    || !entities.dropped.is_empty()
                    || !block_entities.is_empty();
                (diverged || heavy).then_some(k)
            }
            BaselineData::Sealed(_) => None,
        })
        .take(budget)
        .collect();
    for (dim, cx, cz) in keys {
        if let Some(b) = unloaded.baselines.get_mut(&(dim, cx, cz))
            && seal_chunk_baseline(game, dim, cx, cz, b)
        {
            sealed += 1;
        }
    }
    if sealed > 0 {
        horizon_threads::release_free_memory();
    }
}
