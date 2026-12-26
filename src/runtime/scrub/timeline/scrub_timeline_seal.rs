use super::rrbin::{rrbin_decode, rrbin_encode};
use super::scrub_disk_codec::{
    biomes_to_disk, disk_to_biomes, disk_to_light, disk_to_section, light_to_disk, section_to_disk,
};
use super::scrub_disk_types::{DiskBiomesData, DiskLightData, DiskSectionDelta};
use super::scrub_timeline::*;
use super::scrub_timeline_types::*;
use horizon_client::fast_hash::FxHashSet;
use horizon_world::compression::Compression;
use std::collections::HashMap;
use std::sync::Arc;

const SEALED_CLI_WD_LRU_CAP: usize = 16;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct SealedClientWdTick {
    offset: u16,
    block_deltas: Vec<(i32, i32, i32, u32, u32)>,
    section_swaps: Vec<DiskSectionDelta>,
    biome_deltas: Vec<(i32, i32, u16, DiskBiomesData, DiskBiomesData)>,
    light_deltas: Vec<(i32, i32, u16, DiskLightData, DiskLightData)>,
}

pub struct SealedClientWdSeg {
    pub zlib: Vec<u8>,
    pub raw_len: usize,
    pub touched_chunks: Box<[(i32, i32)]>,
}

fn encode_sealed_client_wd_seg(batch: Vec<(usize, TickWorldDeltas)>) -> Option<SealedClientWdSeg> {
    if batch.is_empty() {
        return None;
    }
    let mut touched: FxHashSet<(i32, i32)> = FxHashSet::default();
    let mut ticks = Vec::with_capacity(batch.len());
    for (offset, wd) in batch {
        let mut block_deltas = Vec::with_capacity(wd.block_deltas.len());
        for d in &wd.block_deltas {
            touched.insert((d.x >> 4, d.z >> 4));
            block_deltas.push((d.x, d.y, d.z, d.old_state, d.new_state));
        }
        let mut section_swaps = Vec::with_capacity(wd.section_swaps.len());
        for s in &wd.section_swaps {
            touched.insert((s.cx, s.cz));
            section_swaps.push(DiskSectionDelta {
                cx: s.cx,
                cz: s.cz,
                s_idx: s.s_idx,
                old_section: section_to_disk(&s.old_section),
                new_section: section_to_disk(&s.new_section),
            });
        }
        let mut biome_deltas = Vec::with_capacity(wd.biome_deltas.len());
        for b in &wd.biome_deltas {
            touched.insert((b.cx, b.cz));
            biome_deltas.push((
                b.cx,
                b.cz,
                b.s_idx as u16,
                biomes_to_disk(&b.old_biomes),
                biomes_to_disk(&b.new_biomes),
            ));
        }
        let mut light_deltas = Vec::with_capacity(wd.light_deltas.len());
        for l in &wd.light_deltas {
            touched.insert((l.cx, l.cz));
            light_deltas.push((
                l.cx,
                l.cz,
                l.s_idx as u16,
                light_to_disk(&l.old_light),
                light_to_disk(&l.new_light),
            ));
        }
        ticks.push(SealedClientWdTick {
            offset: offset as u16,
            block_deltas,
            section_swaps,
            biome_deltas,
            light_deltas,
        });
    }
    let raw = rrbin_encode(&ticks).ok()?;
    let raw_len = raw.len();
    let zlib = Compression::Zlib.encode(&raw).unwrap_or(raw);
    let touched_chunks: Box<[(i32, i32)]> = touched.into_iter().collect::<Vec<_>>().into_boxed_slice();
    Some(SealedClientWdSeg {
        zlib,
        raw_len,
        touched_chunks,
    })
}

fn decode_sealed_client_wd_seg(seg: &SealedClientWdSeg) -> Option<HashMap<usize, TickWorldDeltas>> {
    let limit = seg.raw_len.saturating_add(64).max(64 * 1024 * 1024);
    let raw = Compression::Zlib
        .decode(&seg.zlib, limit)
        .unwrap_or_else(|_| seg.zlib.clone());
    let ticks: Vec<SealedClientWdTick> = rrbin_decode(&raw).ok()?;
    let mut map = HashMap::with_capacity(ticks.len());
    for t in ticks {
        let block_deltas = t
            .block_deltas
            .into_iter()
            .map(|(x, y, z, old_state, new_state)| BlockDeltaRecord {
                x,
                y,
                z,
                old_state,
                new_state,
            })
            .collect();
        let section_swaps = t
            .section_swaps
            .into_iter()
            .filter_map(|s| {
                Some(SectionSwapDelta {
                    cx: s.cx,
                    cz: s.cz,
                    s_idx: s.s_idx,
                    old_section: Arc::new(disk_to_section(&s.old_section)?),
                    new_section: Arc::new(disk_to_section(&s.new_section)?),
                })
            })
            .collect();
        let biome_deltas = t
            .biome_deltas
            .into_iter()
            .filter_map(|(cx, cz, s_idx, old_b, new_b)| {
                Some(BiomeDeltaRecord {
                    cx,
                    cz,
                    s_idx: usize::from(s_idx),
                    old_biomes: disk_to_biomes(&old_b)?,
                    new_biomes: disk_to_biomes(&new_b)?,
                })
            })
            .collect();
        let light_deltas = t
            .light_deltas
            .into_iter()
            .filter_map(|(cx, cz, s_idx, old_l, new_l)| {
                Some(LightDeltaRecord {
                    cx,
                    cz,
                    s_idx: usize::from(s_idx),
                    old_light: disk_to_light(&old_l)?,
                    new_light: disk_to_light(&new_l)?,
                })
            })
            .collect();
        map.insert(
            usize::from(t.offset),
            TickWorldDeltas {
                block_deltas,
                section_swaps,
                biome_deltas,
                light_deltas,
            },
        );
    }
    Some(map)
}

impl ScrubHistoryRing {
    pub fn seal_client_world_deltas(&mut self, seg_id: u64, batch: Vec<(usize, TickWorldDeltas)>) {
        if let Some(seg) = encode_sealed_client_wd_seg(batch) {
            self.sealed_world_deltas.insert(seg_id, seg);
        }
    }

    pub fn with_resolved_world_deltas<R>(
        &self,
        wd_ref: &WorldDeltasRef,
        f: impl FnOnce(&TickWorldDeltas) -> R,
    ) -> Option<R> {
        match wd_ref {
            WorldDeltasRef::None => None,
            WorldDeltasRef::Inline(wd) => (!wd.is_empty()).then(|| f(wd)),
            WorldDeltasRef::Sealed { segment_id, offset } => {
                let decoded_arc = {
                    let mut lru = self.sealed_wd_lru.borrow_mut();
                    if let Some(pos) = lru.iter().position(|(id, _)| *id == *segment_id) {
                        let entry = lru.remove(pos).unwrap();
                        let arc = Arc::clone(&entry.1);
                        lru.push_back(entry);
                        Some(arc)
                    } else {
                        None
                    }
                };
                let seg_map = match decoded_arc {
                    Some(arc) => arc,
                    None => {
                        let seg = self.sealed_world_deltas.get(segment_id)?;
                        let decoded = Arc::new(decode_sealed_client_wd_seg(seg)?);
                        let mut lru = self.sealed_wd_lru.borrow_mut();
                        if lru.len() >= SEALED_CLI_WD_LRU_CAP {
                            lru.pop_front();
                        }
                        lru.push_back((*segment_id, Arc::clone(&decoded)));
                        decoded
                    }
                };
                let wd = seg_map.get(offset)?;
                (!wd.is_empty()).then(|| f(wd))
            }
        }
    }

    pub fn prune_sealed_world_deltas(&mut self) {
        if self.sealed_world_deltas.is_empty() {
            return;
        }
        let mut live_ids: FxHashSet<u64> = FxHashSet::default();
        for f in &self.frames {
            if let WorldDeltasRef::Sealed { segment_id, .. } = f.world_deltas {
                live_ids.insert(segment_id);
            }
        }
        self.sealed_world_deltas.retain(|id, _| live_ids.contains(id));
        self.sealed_wd_lru
            .borrow_mut()
            .retain(|(id, _)| live_ids.contains(id));
    }

    pub fn collect_touched_delta_chunks(&self, out: &mut std::collections::HashSet<(i32, i32)>) {
        for seg in self.sealed_world_deltas.values() {
            for &c in seg.touched_chunks.iter() {
                out.insert(c);
            }
        }
        for frame in &self.frames {
            if let WorldDeltasRef::Inline(wd) = &frame.world_deltas {
                for d in &wd.block_deltas {
                    out.insert((d.x >> 4, d.z >> 4));
                }
                for s in &wd.section_swaps {
                    out.insert((s.cx, s.cz));
                }
                for b in &wd.biome_deltas {
                    out.insert((b.cx, b.cz));
                }
                for l in &wd.light_deltas {
                    out.insert((l.cx, l.cz));
                }
            }
        }
    }

    pub fn sealed_wd_stats(&self) -> (usize, usize, usize) {
        let mut z = 0usize;
        let mut r = 0usize;
        for seg in self.sealed_world_deltas.values() {
            z += seg.zlib.len();
            r += seg.raw_len;
        }
        (self.sealed_world_deltas.len(), z, r)
    }
}
