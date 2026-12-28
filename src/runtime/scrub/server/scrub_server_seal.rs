use super::super::{Dim, Game, ItemEntity};
use super::disk_schema::{DiskChunkTicksEntry, DiskItemRtEntry};
use super::hydration_chunks::decode_chunk_ticks_bin;
use super::persistence::encode_chunk_ticks_entry;
use super::rrbin::{rrbin_decode, rrbin_encode};
use super::rrtl::{RrtlBlob, rrtl_decode_blob_raw};
use super::scrub_disk_codec::{
    DiskSectionPoolEncoder, attach_chunk_immutable_meta_from_live, decode_section_pool_parallel,
    disk_to_pooled_chunk, disk_to_section, pooled_chunk_to_disk, section_to_disk,
};
use super::scrub_disk_server_entities::{
    cart_to_disk_server, decode_be_from_disk, disk_server_to_cart, disk_server_to_item_entity,
    encode_be_for_disk, item_entity_to_disk_server,
};
use super::scrub_disk_server_types::DiskCartServer;
use super::scrub_disk_types::{
    DiskBiomesData, DiskBlocksData, DiskLightData, DiskPooledChunk, DiskSectionData,
};
use super::scrub_server_types::ServerSegment;
use horizon_client::{
    chunk::{BIOME_STRATEGY, Chunk, ColumnLayout, Light, NibbleRows, Section, block_strategy},
    containers::BlockEntity,
    fast_hash::FxHashMap,
};
use horizon_core::{paletted::PalettedContainer, ticks::ChunkTicks};
use horizon_gameplay::minecarts::{CART_KEY_Y, Minecart};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub enum SealedBlockDiff {
    Same,
    Sparse(Vec<(u16, u32)>),
    Full(DiskBlocksData),
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub enum SealedBiomeDiff {
    Same,
    Full(DiskBiomesData),
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub enum SealedLightDiff {
    Same,
    Sparse(Vec<(u16, u8)>),
    Full(DiskLightData),
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SealedSectionPatch {
    pub sec_idx: u16,
    pub blocks: SealedBlockDiff,
    pub biomes: SealedBiomeDiff,
    pub light: SealedLightDiff,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SealedChunkPatch {
    pub flags: u8,
    pub sections: Vec<SealedSectionPatch>,
    #[serde(default)]
    pub postprocess: Option<Vec<[i32; 3]>>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub enum SealedChunkDelta {
    Unload,
    Full(DiskPooledChunk),
    Patch(SealedChunkPatch),
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SealedWorldDeltasPayload {
    pub section_pool: Vec<DiskSectionData>,
    pub chunk_deltas: Vec<(u16, u16, (i32, i32), SealedChunkDelta)>,
    pub be_deltas: Vec<(u16, u16, [i32; 3], Option<(String, Vec<u8>)>)>,
    pub chunk_tick_deltas:
        Vec<(u16, u16, (i32, i32), Option<(Vec<DiskChunkTicksEntry>, Vec<DiskChunkTicksEntry>)>)>,
    pub dropped_v2: Vec<u8>,
    pub carts_deltas: Vec<(u16, u16, u32, Option<(DiskCartServer, i64, bool)>)>,
}

#[inline]
fn pack_chunk_flags(c: &Chunk) -> u8 {
    let mut f = 0u8;
    if c.lit {
        f |= 1;
    }
    if c.light_loaded {
        f |= 2;
    }
    if c.fresh {
        f |= 4;
    }
    if c.generated {
        f |= 8;
    }
    f
}

fn diff_section_exact(old: &Section, new: &Section) -> Option<SealedSectionPatch> {
    let blocks = if old.blocks.uniform().is_some() && old.blocks.uniform() == new.blocks.uniform() {
        SealedBlockDiff::Same
    } else {
        let mut a = [0u32; 4096];
        let mut b = [0u32; 4096];
        old.unpack(&mut a);
        new.unpack(&mut b);
        let mut diffs = Vec::new();
        let mut too_many = false;
        for i in 0..4096 {
            if a[i] != b[i] {
                if diffs.len() >= 512 {
                    too_many = true;
                    break;
                }
                diffs.push((i as u16, b[i]));
            }
        }
        if too_many {
            SealedBlockDiff::Full(section_to_disk(new).blocks)
        } else if diffs.is_empty() {
            SealedBlockDiff::Same
        } else {
            SealedBlockDiff::Sparse(diffs)
        }
    };

    let biomes = {
        let oe = old.biomes.strategy().entries();
        let ne = new.biomes.strategy().entries();
        if oe == ne && old.biomes.uniform().is_some() && old.biomes.uniform() == new.biomes.uniform()
        {
            SealedBiomeDiff::Same
        } else if oe == ne {
            let mut a = vec![0u32; oe];
            let mut b = vec![0u32; ne];
            old.biomes.unpack(&mut a);
            new.biomes.unpack(&mut b);
            if a == b {
                SealedBiomeDiff::Same
            } else {
                SealedBiomeDiff::Full(section_to_disk(new).biomes)
            }
        } else {
            SealedBiomeDiff::Full(section_to_disk(new).biomes)
        }
    };

    let light = match (&old.light, &new.light) {
        (Light::Uniform(a), Light::Uniform(b)) if a == b => SealedLightDiff::Same,
        (Light::Sky(la, ba), Light::Sky(lb, bb)) if ba == bb && la.to_layer() == lb.to_layer() => {
            SealedLightDiff::Same
        }
        (Light::Block(la, sa), Light::Block(lb, sb))
            if sa == sb && la.to_layer() == lb.to_layer() =>
        {
            SealedLightDiff::Same
        }
        _ => {
            let mut a = [0u8; 4096];
            let mut b = [0u8; 4096];
            old.light.copy_run(0, &mut a);
            new.light.copy_run(0, &mut b);
            let mut diffs = Vec::new();
            let mut too_many = false;
            for i in 0..4096 {
                if a[i] != b[i] {
                    if diffs.len() >= 256 {
                        too_many = true;
                        break;
                    }
                    diffs.push((i as u16, b[i]));
                }
            }
            if too_many {
                SealedLightDiff::Full(section_to_disk(new).light)
            } else if diffs.is_empty() {
                SealedLightDiff::Same
            } else {
                SealedLightDiff::Sparse(diffs)
            }
        }
    };

    if matches!(blocks, SealedBlockDiff::Same)
        && matches!(biomes, SealedBiomeDiff::Same)
        && matches!(light, SealedLightDiff::Same)
    {
        return None;
    }
    Some(SealedSectionPatch {
        sec_idx: 0,
        blocks,
        biomes,
        light,
    })
}

pub fn apply_sealed_chunk_patch(old: &Chunk, patch: &SealedChunkPatch) -> Chunk {
    let mut chunk = old.clone();
    for sp in &patch.sections {
        let idx = sp.sec_idx as usize;
        if idx >= chunk.sections.len() {
            continue;
        }
        match &sp.blocks {
            SealedBlockDiff::Same => {}
            SealedBlockDiff::Sparse(diffs) => {
                let mut arr = [0u32; 4096];
                chunk.sections[idx].unpack(&mut arr);
                for &(i, val) in diffs {
                    if (i as usize) < 4096 {
                        arr[i as usize] = val;
                    }
                }
                chunk.replace_blocks(idx, &arr);
            }
            SealedBlockDiff::Full(fb) => {
                let dummy = DiskSectionData {
                    blocks: fb.clone(),
                    biomes: DiskBiomesData::Uniform(0),
                    light: DiskLightData::Uniform(0),
                };
                if let Some(sec) = disk_to_section(&dummy) {
                    let mut arr = [0u32; 4096];
                    sec.unpack(&mut arr);
                    chunk.replace_blocks(idx, &arr);
                }
            }
        }
        if !matches!(sp.biomes, SealedBiomeDiff::Same)
            || !matches!(sp.light, SealedLightDiff::Same)
        {
            let sec = Arc::make_mut(&mut chunk.sections[idx]);
            if let SealedBiomeDiff::Full(fb) = &sp.biomes {
                let dummy = DiskSectionData {
                    blocks: DiskBlocksData::Uniform(0),
                    biomes: fb.clone(),
                    light: DiskLightData::Uniform(0),
                };
                if let Some(dec) = disk_to_section(&dummy) {
                    sec.biomes = dec.biomes;
                }
            }
            let mut need_compact = false;
            match &sp.light {
                SealedLightDiff::Same => {}
                SealedLightDiff::Sparse(diffs) => {
                    let mut buf = [0u8; 4096];
                    sec.light.copy_run(0, &mut buf);
                    for &(i, v) in diffs {
                        if (i as usize) < 4096 {
                            buf[i as usize] = v;
                        }
                    }
                    sec.light = Light::from_slice(&buf);
                    need_compact = true;
                }
                SealedLightDiff::Full(fl) => {
                    sec.light = match fl {
                        DiskLightData::Uniform(v) => Light::Uniform(*v),
                        DiskLightData::Sky(v, b) => {
                            if let Ok(arr) = <[u8; 2048]>::try_from(v.as_slice()) {
                                Light::Sky(horizon_client::chunk::NibbleRows::from_layer(&arr), *b)
                            } else {
                                Light::Uniform(0)
                            }
                        }
                        DiskLightData::Block(v, s) => {
                            if let Ok(arr) = <[u8; 2048]>::try_from(v.as_slice()) {
                                Light::Block(
                                    horizon_client::chunk::NibbleRows::from_layer(&arr),
                                    *s,
                                )
                            } else {
                                Light::Uniform(0)
                            }
                        }
                        DiskLightData::Full(v) => {
                            need_compact = true;
                            if let Ok(arr) = <[u8; 4096]>::try_from(v.as_slice()) {
                                Light::from_slice(&arr)
                            } else {
                                Light::Uniform(0)
                            }
                        }
                    };
                }
            }
            if need_compact {
                sec.compact();
            }
        }
    }
    chunk.lit = patch.flags & 1 != 0;
    chunk.light_loaded = patch.flags & 2 != 0;
    chunk.fresh = patch.flags & 4 != 0;
    chunk.generated = patch.flags & 8 != 0;
    if let Some(pp) = &patch.postprocess {
        chunk.postprocess = pp.clone();
    }
    chunk
}

pub fn seal_segment_world_deltas(
    seg: &mut ServerSegment,
    game: &Game<'_>,
    known_chunks: &mut HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>>,
) {
    if seg.sealed_world_deltas.is_some() || seg.sealed_mob_patches.is_none() {
        return;
    }
    if seg.is_keyframe {
        known_chunks.clear();
        for (&dim, map) in &seg.header_chunks {
            known_chunks.insert(dim, (**map).clone());
        }
    }

    let facts = game.res.facts();
    let mut sec_pool = DiskSectionPoolEncoder::default();
    let mut chunk_deltas: Vec<(u16, u16, (i32, i32), SealedChunkDelta)> = Vec::new();
    let mut be_deltas: Vec<(u16, u16, [i32; 3], Option<(String, Vec<u8>)>)> = Vec::new();
    let mut chunk_tick_deltas: Vec<(
        u16,
        u16,
        (i32, i32),
        Option<(Vec<DiskChunkTicksEntry>, Vec<DiskChunkTicksEntry>)>,
    )> = Vec::new();
    let mut dropped_raw: Vec<(u16, u16, u32, Option<(Arc<ItemEntity>, i64, bool)>)> = Vec::new();
    let mut carts_deltas: Vec<(u16, u16, u32, Option<(DiskCartServer, i64, bool)>)> = Vec::new();

    let mut ch_full = 0u32;
    let mut ch_patch = 0u32;
    for (t_idx, rec) in seg.ticks.iter_mut().enumerate() {
        let gt = rec.game_time;
        for (dim, lrec) in rec.levels.iter_mut() {
            let Some(d) = lrec.deltas.as_mut() else {
                continue;
            };
            if d.chunk_changes.is_empty()
                && d.be_changes.is_empty()
                && d.chunk_tick_changes.is_empty()
                && d.dropped_changes.is_empty()
                && d.carts_changes.is_empty()
            {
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
            let kmap = known_chunks.entry(*dim).or_default();
            if !d.chunk_changes.is_empty() {
                let ch_box = std::mem::take(&mut d.chunk_changes);
                for (pos, opt_c) in ch_box.into_vec() {
                    match opt_c {
                        None => {
                            kmap.remove(&pos);
                            chunk_deltas.push((t_idx as u16, d_idx, pos, SealedChunkDelta::Unload));
                        }
                        Some(new_c) => {
                            let delta = if let Some(old_c) = kmap.get(&pos)
                                && old_c.min_y() == new_c.min_y()
                                && old_c.sections.len() == new_c.sections.len()
                            {
                                let mut sec_patches = Vec::new();
                                for (sy, (os, ns)) in
                                    old_c.sections.iter().zip(new_c.sections.iter()).enumerate()
                                {
                                    if Arc::ptr_eq(os, ns) {
                                        continue;
                                    }
                                    if let Some(mut sp) = diff_section_exact(os, ns) {
                                        sp.sec_idx = sy as u16;
                                        sec_patches.push(sp);
                                    }
                                }
                                ch_patch = ch_patch.saturating_add(1);
                                let postprocess = (old_c.postprocess != new_c.postprocess)
                                    .then(|| new_c.postprocess.clone());
                                SealedChunkDelta::Patch(SealedChunkPatch {
                                    flags: pack_chunk_flags(&new_c),
                                    sections: sec_patches,
                                    postprocess,
                                })
                            } else {
                                ch_full = ch_full.saturating_add(1);
                                SealedChunkDelta::Full(pooled_chunk_to_disk(&new_c, &mut sec_pool))
                            };
                            kmap.insert(pos, new_c);
                            chunk_deltas.push((t_idx as u16, d_idx, pos, delta));
                        }
                    }
                }
            }
            if !d.be_changes.is_empty() {
                let live_chunks = if game.dim == *dim {
                    Some(&game.world.chunks)
                } else {
                    game.levels.parked.get(dim).map(|p| &p.world.chunks)
                };
                let be_box = std::mem::take(&mut d.be_changes);
                let mut kept_bes = Vec::new();
                for (pos, opt_be) in be_box.into_vec() {
                    if let Some(ref be) = opt_be
                        && matches!(
                            be.as_ref(),
                            BlockEntity::CreakingHeart(_)
                                | BlockEntity::TrialSpawner(_)
                                | BlockEntity::Spawner(_)
                                | BlockEntity::Sculk(_)
                                | BlockEntity::Beacon(_)
                                | BlockEntity::Jukebox(_)
                                | BlockEntity::Brewing(_)
                                | BlockEntity::Sign(_)
                        )
                    {
                        kept_bes.push((pos, Some(Arc::clone(be))));
                        continue;
                    }
                    let enc = opt_be.map(|be| {
                        let bname = if pos.1 == CART_KEY_Y {
                            "minecraft:chest".to_owned()
                        } else {
                            let ck = (pos.0 >> 4, pos.2 >> 4);
                            kmap.get(&ck)
                                .or_else(|| live_chunks.and_then(|m| m.get(&ck)))
                                .map(|c| {
                                    facts
                                        .get(c.block(pos.0 & 15, pos.1, pos.2 & 15))
                                        .name
                                        .as_ref()
                                        .to_owned()
                                })
                                .unwrap_or_else(|| "minecraft:stone".to_owned())
                        };
                        let (_, rname, bytes) = encode_be_for_disk(pos, &be, &bname);
                        (rname, bytes)
                    });
                    be_deltas.push((t_idx as u16, d_idx, [pos.0, pos.1, pos.2], enc));
                }
                if !kept_bes.is_empty() {
                    d.be_changes = kept_bes.into_boxed_slice();
                }
            }
            if !d.chunk_tick_changes.is_empty() {
                let ct_box = std::mem::take(&mut d.chunk_tick_changes);
                for (pos, opt_pair) in ct_box.into_vec() {
                    let enc = opt_pair.map(|pair| {
                        let bt = encode_chunk_ticks_entry(pos.0, pos.1, &pair.0, gt)
                            .into_iter()
                            .collect();
                        let ft = encode_chunk_ticks_entry(pos.0, pos.1, &pair.1, gt)
                            .into_iter()
                            .collect();
                        (bt, ft)
                    });
                    chunk_tick_deltas.push((t_idx as u16, d_idx, pos, enc));
                }
            }
            if !d.dropped_changes.is_empty() {
                let dr_box = std::mem::take(&mut d.dropped_changes);
                for (id, opt_it) in dr_box.into_vec() {
                    dropped_raw.push((t_idx as u16, d_idx, id, opt_it));
                }
            }
            if !d.carts_changes.is_empty() {
                let ca_box = std::mem::take(&mut d.carts_changes);
                for (id, opt_c) in ca_box.into_vec() {
                    let enc = opt_c.map(|(c, bgt, ticking)| (cart_to_disk_server(&c), bgt, ticking));
                    carts_deltas.push((t_idx as u16, d_idx, id, enc));
                }
            }
            if d.is_empty() {
                lrec.deltas = None;
            }
        }
    }

    seg.sealed_world_counts = [
        ch_full,
        ch_patch,
        be_deltas.len() as u32,
        chunk_tick_deltas.len() as u32,
        (dropped_raw.len() + carts_deltas.len()) as u32,
    ];
    if chunk_deltas.is_empty()
        && be_deltas.is_empty()
        && chunk_tick_deltas.is_empty()
        && dropped_raw.is_empty()
        && carts_deltas.is_empty()
    {
        seg.sealed_world_deltas = Some(RrtlBlob::RamZlib {
            data: Vec::new(),
            raw_len: 0,
        });
        return;
    }

    // Group identical BE/cart streams together inside Zlib's 32 KB LZ77 window.
    be_deltas.sort_unstable_by_key(|e| (e.1, e.2, e.0));
    carts_deltas.sort_unstable_by_key(|e| (e.1, e.2, e.0));
    let dropped_v2 = encode_sealed_items_v2(&dropped_raw);

    let payload = SealedWorldDeltasPayload {
        section_pool: sec_pool.pool,
        chunk_deltas,
        be_deltas,
        chunk_tick_deltas,
        dropped_v2,
        carts_deltas,
    };
    if let Ok(raw) = rrbin_encode(&payload) {
        let raw_len = raw.len();
        let data = horizon_world::compression::Compression::Zlib
            .encode(&raw)
            .unwrap_or(raw);
        seg.sealed_world_deltas = Some(RrtlBlob::RamZlib { data, raw_len });
    }
}

pub fn decode_segment_world_deltas(blob: &RrtlBlob) -> Option<SealedWorldDeltasPayload> {
    if blob.raw_bytes() == 0 {
        return None;
    }
    let raw = rrtl_decode_blob_raw(blob)?;
    rrbin_decode(&raw).ok()
}

pub struct DecodedSegWorldDeltas {
    pub sec_pool: Vec<Arc<Section>>,
    pub chunks: HashMap<(usize, Dim), Vec<((i32, i32), SealedChunkDelta)>>,
    pub bes: HashMap<(usize, Dim), Vec<((i32, i32, i32), Option<Arc<BlockEntity>>)>>,
    pub ticks: HashMap<(usize, Dim), Vec<((i32, i32), Option<Arc<(ChunkTicks, ChunkTicks)>>)>>,
    pub dropped: HashMap<(usize, Dim), Vec<(u32, Option<(Arc<ItemEntity>, i64, bool)>)>>,
    pub carts: HashMap<(usize, Dim), Vec<(u32, Option<(Arc<Minecart>, i64, bool)>)>>,
}

pub fn prepare_decoded_world_deltas(
    seg: &ServerSegment,
    end_ti: usize,
) -> Option<DecodedSegWorldDeltas> {
    let blob = seg.sealed_world_deltas.as_ref()?;
    let payload = decode_segment_world_deltas(blob)?;
    let sec_pool = decode_section_pool_parallel(&payload.section_pool);
    let mut chunks: HashMap<(usize, Dim), Vec<((i32, i32), SealedChunkDelta)>> = HashMap::new();
    for (ti, di, pos, delta) in payload.chunk_deltas {
        let t = ti as usize;
        if t <= end_ti
            && let Some(&dim) = seg.dim_table.get(di as usize)
        {
            chunks.entry((t, dim)).or_default().push((pos, delta));
        }
    }
    let mut bes: HashMap<(usize, Dim), Vec<((i32, i32, i32), Option<Arc<BlockEntity>>)>> =
        HashMap::new();
    for (ti, di, pos, enc) in payload.be_deltas {
        let t = ti as usize;
        if t <= end_ti
            && let Some(&dim) = seg.dim_table.get(di as usize)
        {
            let be = enc
                .as_ref()
                .and_then(|(bn, bytes)| decode_be_from_disk(bn, bytes))
                .map(|(_, b)| Arc::new(b));
            bes.entry((t, dim))
                .or_default()
                .push(((pos[0], pos[1], pos[2]), be));
        }
    }
    let mut ticks: HashMap<(usize, Dim), Vec<((i32, i32), Option<Arc<(ChunkTicks, ChunkTicks)>>)>> =
        HashMap::new();
    for (ti, di, pos, enc) in payload.chunk_tick_deltas {
        let t = ti as usize;
        if t <= end_ti
            && let Some(&dim) = seg.dim_table.get(di as usize)
        {
            let pair = enc.map(|(bt_v, ft_v)| {
                let bt = decode_chunk_ticks_bin(&bt_v).remove(&pos).unwrap_or_default();
                let ft = decode_chunk_ticks_bin(&ft_v).remove(&pos).unwrap_or_default();
                Arc::new((bt, ft))
            });
            ticks.entry((t, dim)).or_default().push((pos, pair));
        }
    }
    let mut dropped: HashMap<(usize, Dim), Vec<(u32, Option<(Arc<ItemEntity>, i64, bool)>)>> =
        HashMap::new();
    for (ti, di, id, val) in decode_sealed_items_v2(&payload.dropped_v2) {
        let t = ti as usize;
        if t <= end_ti
            && let Some(&dim) = seg.dim_table.get(di as usize)
        {
            dropped.entry((t, dim)).or_default().push((id, val));
        }
    }
    let mut carts: HashMap<(usize, Dim), Vec<(u32, Option<(Arc<Minecart>, i64, bool)>)>> =
        HashMap::new();
    for (ti, di, id, enc) in payload.carts_deltas {
        let t = ti as usize;
        if t <= end_ti
            && let Some(&dim) = seg.dim_table.get(di as usize)
        {
            let val = enc.and_then(|(dc, bgt, ticking)| {
                disk_server_to_cart(&dc).map(|c| (Arc::new(c), bgt, ticking))
            });
            carts.entry((t, dim)).or_default().push((id, val));
        }
    }
    Some(DecodedSegWorldDeltas {
        sec_pool,
        chunks,
        bes,
        ticks,
        dropped,
        carts,
    })
}

pub fn apply_sealed_chunk_delta_to_map(
    pos: (i32, i32),
    delta: &SealedChunkDelta,
    sec_pool: &[Arc<Section>],
    c_map: &mut FxHashMap<(i32, i32), Arc<Chunk>>,
) {
    match delta {
        SealedChunkDelta::Unload => {
            c_map.remove(&pos);
        }
        SealedChunkDelta::Full(pc) => {
            if let Some(mut ch) = disk_to_pooled_chunk(pc, sec_pool) {
                if let Some(prev) = c_map.get(&pos) {
                    attach_chunk_immutable_meta_from_live(&mut ch, prev);
                }
                c_map.insert(pos, Arc::new(ch));
            }
        }
        SealedChunkDelta::Patch(patch) => {
            if let Some(old) = c_map.get(&pos) {
                let updated = apply_sealed_chunk_patch(old, patch);
                c_map.insert(pos, Arc::new(updated));
            }
        }
    }
}

pub fn reconstruct_chunks_before_seg(
    segments: &std::collections::VecDeque<ServerSegment>,
    seg_idx: usize,
) -> HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>> {
    let mut kf_idx = seg_idx;
    while kf_idx > 0 && !segments[kf_idx].is_keyframe {
        kf_idx -= 1;
    }
    let mut out: HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>> = segments
        .get(kf_idx)
        .map(decode_segment_header_chunks)
        .unwrap_or_default();
    for s in segments.iter().skip(kf_idx).take(seg_idx.saturating_sub(kf_idx)) {
        let mut wd = prepare_decoded_world_deltas(s, s.ticks.len().saturating_sub(1));
        for (ti, rec) in s.ticks.iter().enumerate() {
            for (dim, lrec) in rec.levels.iter() {
                if let Some(ref mut d) = wd
                    && let Some(cd_list) = d.chunks.remove(&(ti, *dim))
                {
                    let c_map = out.entry(*dim).or_default();
                    for (pos, delta) in &cd_list {
                        apply_sealed_chunk_delta_to_map(*pos, delta, &d.sec_pool, c_map);
                    }
                }
                if !lrec.chunk_changes().is_empty() {
                    let c_map = out.entry(*dim).or_default();
                    for (pos, opt_c) in lrec.chunk_changes() {
                        match opt_c {
                            Some(c) => {
                                c_map.insert(*pos, Arc::clone(c));
                            }
                            None => {
                                c_map.remove(pos);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}
