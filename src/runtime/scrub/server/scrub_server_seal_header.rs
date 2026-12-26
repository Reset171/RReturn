use super::super::{Dim, Game};
use super::disk_schema::DiskChunkTicksEntry;
use super::hydration_chunks::decode_chunk_ticks_bin;
use super::persistence::encode_chunk_ticks_entry;
use super::rrbin::{rrbin_decode, rrbin_encode};
use super::rrtl::{RrtlBlob, rrtl_decode_blob_raw};
use super::scrub_disk_codec::{
    DiskSectionPoolEncoder, decode_section_pool_parallel, disk_to_pooled_chunk, pack_tag_bytes,
    pooled_chunk_to_disk, unpack_tag_bytes,
};
use super::scrub_disk_server_entities::{decode_be_from_disk, encode_be_for_disk};
use super::scrub_disk_types::{DiskPooledChunk, DiskSectionData};
use super::scrub_server_types::ServerSegment;
use horizon_client::{chunk::Chunk, containers::BlockEntity, fast_hash::FxHashMap};
use horizon_core::{nbt::Tag, ticks::ChunkTicks};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(serde::Serialize, serde::Deserialize)]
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
        seg.sealed_header = Some(RrtlBlob::RamZlib {
            data: Vec::new(),
            raw_len: 0,
        });
        return;
    }

    let facts = game.res.facts();
    let mut sec_pool = DiskSectionPoolEncoder::default();

    let mut header_chunks = Vec::with_capacity(seg.header_chunks.len());
    for (&dim, map) in &seg.header_chunks {
        let d_idx = seg_dim_idx(&mut seg.dim_table, dim);
        let mut entries = Vec::with_capacity(map.len());
        for (&pos, ch) in map.iter() {
            entries.push((pos, pooled_chunk_to_disk(ch, &mut sec_pool)));
        }
        header_chunks.push((d_idx, entries));
    }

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

    let mut header_block_entities = Vec::with_capacity(seg.header_block_entities.len());
    for (&dim, map) in &seg.header_block_entities {
        let d_idx = seg_dim_idx(&mut seg.dim_table, dim);
        let hdr_chunks = seg.header_chunks.get(&dim);
        let live_chunks = if game.dim == dim {
            Some(&game.world.chunks)
        } else {
            game.levels.parked.get(&dim).map(|p| &p.world.chunks)
        };
        let list = map
            .iter()
            .map(|(&pos, be)| {
                let bn = if pos.1 == horizon_gameplay::minecarts::CART_KEY_Y {
                    "minecraft:chest".to_owned()
                } else {
                    let key = (pos.0 >> 4, pos.2 >> 4);
                    hdr_chunks
                        .and_then(|m| m.get(&key))
                        .or_else(|| live_chunks.and_then(|m| m.get(&key)))
                        .map(|c| {
                            facts
                                .get(c.block(pos.0 & 15, pos.1, pos.2 & 15))
                                .name
                                .as_ref()
                                .to_owned()
                        })
                        .unwrap_or_else(|| "minecraft:stone".to_owned())
                };
                encode_be_for_disk(pos, be, &bn)
            })
            .collect();
        header_block_entities.push((d_idx, list));
    }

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
    if let Ok(raw) = rrbin_encode(&payload) {
        let raw_len = raw.len();
        let data = horizon_world::compression::Compression::Zlib
            .encode(&raw)
            .unwrap_or(raw);
        seg.sealed_header = Some(RrtlBlob::RamZlib { data, raw_len });
        seg.header_chunks.clear();
        seg.header_chunks.shrink_to_fit();
        seg.header_chunk_ticks.clear();
        seg.header_chunk_ticks.shrink_to_fit();
        seg.header_block_entities.clear();
        seg.header_block_entities.shrink_to_fit();
        seg.header_persist_raw.clear();
        seg.header_persist_raw.shrink_to_fit();
        seg.header_persist_uuids.clear();
        seg.header_persist_uuids.shrink_to_fit();
        seg.header_inhabited.clear();
        seg.header_inhabited.shrink_to_fit();
    }
}

pub fn decode_segment_header_payload(blob: &RrtlBlob) -> Option<SealedHeaderPayload> {
    if blob.raw_bytes() == 0 {
        return None;
    }
    let raw = rrtl_decode_blob_raw(blob)?;
    rrbin_decode(&raw).ok()
}

pub fn decode_segment_header(seg: &ServerSegment) -> DecodedSegHeader {
    if let Some(blob) = &seg.sealed_header
        && let Some(p) = decode_segment_header_payload(blob)
    {
        let sec_pool = decode_section_pool_parallel(&p.section_pool);
        let mut chunks = HashMap::with_capacity(p.header_chunks.len());
        for (d_idx, list) in &p.header_chunks {
            if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
                let mut map = FxHashMap::default();
                for (pos, pc) in list {
                    if let Some(ch) = disk_to_pooled_chunk(pc, &sec_pool) {
                        map.insert(*pos, Arc::new(ch));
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
        let mut block_entities = HashMap::with_capacity(p.header_block_entities.len());
        for (d_idx, list) in &p.header_block_entities {
            if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
                let mut map = HashMap::new();
                for &(pos, ref bn, ref bytes) in list {
                    if let Some((_, be)) = decode_be_from_disk(bn, bytes) {
                        map.insert((pos[0], pos[1], pos[2]), Arc::new(be));
                    }
                }
                block_entities.insert(dim, map);
            }
        }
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
    let Some(blob) = &seg.sealed_header else {
        return HashMap::new();
    };
    let Some(p) = decode_segment_header_payload(blob) else {
        return HashMap::new();
    };
    let sec_pool = decode_section_pool_parallel(&p.section_pool);
    let mut chunks = HashMap::with_capacity(p.header_chunks.len());
    for (d_idx, list) in &p.header_chunks {
        if let Some(&dim) = seg.dim_table.get(*d_idx as usize) {
            let mut map = FxHashMap::default();
            for (pos, pc) in list {
                if let Some(ch) = disk_to_pooled_chunk(pc, &sec_pool) {
                    map.insert(*pos, Arc::new(ch));
                }
            }
            chunks.insert(dim, map);
        }
    }
    chunks
}
