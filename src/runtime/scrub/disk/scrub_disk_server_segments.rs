use super::super::{Dim, Game, chat::WorldClock};
use super::disk_schema::*;
use super::fangs_ext::rreturn_build_fangs;
use super::hydration_chunks::decode_chunk_ticks_bin;
use super::lan_play_ext::GuestPlayContinuitySnapshot;
use super::ordered_ext::OrderedStateSnapshot;
use super::persistence::encode_chunk_ticks_entry;
use super::policy::RollbackPolicy;
use super::rrtl::{RrtlBlob, rrtl_blob_to_lz4_pair};
use super::scrub_disk_codec::*;
use super::scrub_disk_server_entities::*;
use super::scrub_disk_server_level_codec::*;
use super::scrub_disk_types::*;
use super::scrub_server_journal::{ChunkBaseline, ChunkHistoryEntry, UnloadedChunkJournal};
use super::scrub_server_types::*;
use super::snapshots::*;
use super::types::UnloadedChunkEntities;
use horizon_client::{
    advancements::Progress,
    chunk::{Chunk, Light, Section, BIOME_STRATEGY},
    command_storage::CommandStorage,
    containers::BlockEntity,
    cooldowns::Cooldowns,
    effects::{PlayerEffects, SavedEffect},
    fast_hash::FxHashMap,
    first_person::{SwingAnimation, SwingDescription, SwingState},
    gamerules::GameRules,
    items::ItemStack,
    nether_portal::PortalState,
    random_sequences::RandomSequences,
    recipe_book::Settings as RecipeBookSettings,
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    world::HealthRules,
    worldborder::WorldBorder,
};
use horizon_core::{geometry::Vec3, nbt::Tag, position::BlockPos, ticks::ChunkTicks};
use horizon_mod_runtime::attachments::{Attachments, ResidentAttachments};
use horizon_world::ground_support::GroundState;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::scrub_disk_blobs::*;
use super::scrub_disk_server_codec::*;
use super::scrub_disk_server_decode::*;
use super::scrub_disk_server_types::*;
use super::scrub_disk_server_unloaded::*;

pub fn server_seg_to_disk(
    game: &Game<'_>,
    seg: &ServerSegment,
    known_seed: Option<&HashMap<Dim, HashSet<u32>>>,
    base_chunks_seed: Option<&HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>>>,
) -> DiskServerSegPayload {
    let decoded_hdr_opt = seg
        .sealed_header
        .is_some()
        .then(|| decode_segment_header_with_game(seg, Some(game)));
    let mut chunk_caches: HashMap<Dim, HashMap<(i32, i32), Arc<Chunk>>> = HashMap::new();
    let mut sec_pool = DiskSectionPoolEncoder::default();
    let facts = game.res.facts();
    let reg = Some(game.pack.assets.registry);
    let mut header_chunks = Vec::new();
    if let Some(ref dh) = decoded_hdr_opt {
        for (&dim, map) in &dh.chunks {
            let cache = chunk_caches.entry(dim).or_default();
            let mut entries = Vec::with_capacity(map.len());
            for (&pos, ch) in map.iter() {
                cache.insert(pos, Arc::clone(ch));
                entries.push((pos, pooled_chunk_to_disk(ch, &mut sec_pool)));
            }
            header_chunks.push((dim.id().to_owned(), entries));
        }
    } else {
        for (&dim, map) in &seg.header_chunks {
            let cache = chunk_caches.entry(dim).or_default();
            let mut entries = Vec::with_capacity(map.len());
            for (&pos, ch) in map.iter() {
                cache.insert(pos, Arc::clone(ch));
                entries.push((pos, pooled_chunk_to_disk(ch, &mut sec_pool)));
            }
            header_chunks.push((dim.id().to_owned(), entries));
        }
    }
    if let Some(seed_chunks) = base_chunks_seed {
        for (&dim, map) in seed_chunks {
            let cache = chunk_caches.entry(dim).or_default();
            for (&pos, ch) in map {
                cache.entry(pos).or_insert_with(|| Arc::clone(ch));
            }
        }
    }
    let mut header_chunk_block_ticks = Vec::new();
    let mut header_chunk_fluid_ticks = Vec::new();
    if let Some(ref dh) = decoded_hdr_opt {
        for (&dim, map) in &dh.chunk_ticks {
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
            header_chunk_block_ticks.push((dim.id().to_owned(), b_entries));
            header_chunk_fluid_ticks.push((dim.id().to_owned(), f_entries));
        }
    } else {
        for (&dim, map) in &seg.header_chunk_ticks {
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
            header_chunk_block_ticks.push((dim.id().to_owned(), b_entries));
            header_chunk_fluid_ticks.push((dim.id().to_owned(), f_entries));
        }
    }
    let mut header_block_entities = Vec::new();
    let encode_be_map = |dim: Dim,
                         map: &HashMap<(i32, i32, i32), Arc<BlockEntity>>,
                         cache: &HashMap<(i32, i32), Arc<Chunk>>|
     -> Vec<([i32; 3], String, Vec<u8>)> {
        let live_chunks = if game.dim == dim {
            Some(&game.world.chunks)
        } else {
            game.levels.parked.get(&dim).map(|p| &p.world.chunks)
        };
        map.iter()
            .map(|(&pos, be)| {
                let bn = if pos.1 == horizon_gameplay::minecarts::CART_KEY_Y {
                    "minecraft:chest".to_owned()
                } else {
                    let key = (pos.0 >> 4, pos.2 >> 4);
                    cache
                        .get(&key)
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
            .collect()
    };
    if let Some(ref dh) = decoded_hdr_opt {
        for (&dim, map) in &dh.block_entities {
            let cache = chunk_caches.entry(dim).or_default();
            header_block_entities.push((dim.id().to_owned(), encode_be_map(dim, map, cache)));
        }
    } else {
        for (&dim, map) in &seg.header_block_entities {
            let cache = chunk_caches.entry(dim).or_default();
            header_block_entities.push((dim.id().to_owned(), encode_be_map(dim, map, cache)));
        }
    }
    let sealed_full_payload = seg
        .sealed_full_mobs
        .as_ref()
        .and_then(decode_segment_full_mobs);
    let header_mobs: Vec<(String, Vec<DiskMobFull>)> = if !seg.header_mobs.is_empty() {
        seg.header_mobs
            .iter()
            .map(|(&dim, list)| {
                (
                    dim.id().to_owned(),
                    list.iter().map(|m| mob_full_to_disk(m, None, reg)).collect(),
                )
            })
            .collect()
    } else if let Some(ref payload) = sealed_full_payload {
        payload
            .header_mobs
            .iter()
            .filter_map(|(d_idx, list)| {
                seg.dim_table
                    .get(*d_idx as usize)
                    .map(|dim| (dim.id().to_owned(), list.clone()))
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut sealed_spawns_by_tick: HashMap<(usize, String), Vec<(u32, DiskMobFull)>> =
        HashMap::new();
    if let Some(payload) = sealed_full_payload {
        for (t_idx, d_idx, id, dm) in payload.spawn_mobs {
            if let Some(dim) = seg.dim_table.get(d_idx as usize) {
                sealed_spawns_by_tick
                    .entry((t_idx as usize, dim.id().to_owned()))
                    .or_default()
                    .push((id, dm));
            }
        }
    }
    let header_persist_raw: Vec<(String, Vec<(u32, Vec<u8>)>)> = if let Some(ref dh) =
        decoded_hdr_opt
    {
        dh.persist_raw
            .iter()
            .map(|(&dim, map)| {
                (
                    dim.id().to_owned(),
                    map.iter().map(|(&id, t)| (id, pack_tag_bytes(t))).collect(),
                )
            })
            .collect()
    } else {
        seg.header_persist_raw
            .iter()
            .map(|(&dim, map)| {
                (
                    dim.id().to_owned(),
                    map.iter().map(|(&id, t)| (id, pack_tag_bytes(t))).collect(),
                )
            })
            .collect()
    };
    let header_persist_uuids: Vec<(String, Vec<(u32, [i32; 4])>)> = if let Some(ref dh) =
        decoded_hdr_opt
    {
        dh.persist_uuids
            .iter()
            .map(|(&dim, map)| (dim.id().to_owned(), map.iter().map(|(&id, &u)| (id, u)).collect()))
            .collect()
    } else {
        seg.header_persist_uuids
            .iter()
            .map(|(&dim, map)| (dim.id().to_owned(), map.iter().map(|(&id, &u)| (id, u)).collect()))
            .collect()
    };
    let header_inhabited: Vec<(String, Vec<((i32, i32), i64)>)> = if let Some(ref dh) =
        decoded_hdr_opt
    {
        dh.inhabited
            .iter()
            .map(|(&dim, map)| (dim.id().to_owned(), map.iter().map(|(&k, &v)| (k, v)).collect()))
            .collect()
    } else {
        seg.header_inhabited
            .iter()
            .map(|(&dim, map)| (dim.id().to_owned(), map.iter().map(|(&k, &v)| (k, v)).collect()))
            .collect()
    };
    let (dim_table, sealed_mob_patches_blob, omitted_by_tick) =
        if let Some(blob) = &seg.sealed_mob_patches {
            (
                seg.dim_table.iter().map(|d| d.id().to_owned()).collect(),
                rrtl_blob_to_lz4_pair(blob),
                Vec::new(),
            )
        } else {
            let empty_seed = HashMap::new();
            let (dt, blob_opt, omitted) =
                seg.compact_mobs_for_disk(known_seed.unwrap_or(&empty_seed));
            (
                dt.iter().map(|d| d.id().to_owned()).collect(),
                blob_opt,
                omitted,
            )
        };
    let mut ticks = Vec::with_capacity(seg.ticks.len());
    let mut dropped_caches: HashMap<
        Dim,
        (
            HashMap<u32, (Arc<super::super::ItemEntity>, i64, bool)>,
            Vec<u32>,
        ),
    > = HashMap::new();
    let mut carts_caches: HashMap<
        Dim,
        (
            HashMap<u32, (Arc<horizon_gameplay::minecarts::Minecart>, i64, bool)>,
            Vec<u32>,
        ),
    > = HashMap::new();
    let mut decoded_world = prepare_decoded_world_deltas(seg, seg.ticks.len().saturating_sub(1));
    let mut sealed_chunk_state: HashMap<Dim, FxHashMap<(i32, i32), Arc<Chunk>>> = if decoded_world.is_some() {
        chunk_caches
            .iter()
            .map(|(&d, m)| (d, m.iter().map(|(&k, v)| (k, Arc::clone(v))).collect()))
            .collect()
    } else {
        HashMap::new()
    };
    let mut prev_tick: Option<&ServerTickRecord> = None;
    for (t_idx, t) in seg.ticks.iter().enumerate() {
        let mut patched_holder: Option<ServerTickRecord> = None;
        if let Some(ref mut wd) = decoded_world {
            let mut has_any = false;
            for (dim, _) in t.levels.iter() {
                if wd.chunks.contains_key(&(t_idx, *dim))
                    || wd.bes.contains_key(&(t_idx, *dim))
                    || wd.ticks.contains_key(&(t_idx, *dim))
                    || wd.dropped.contains_key(&(t_idx, *dim))
                    || wd.carts.contains_key(&(t_idx, *dim))
                {
                    has_any = true;
                    break;
                }
            }
            if has_any {
                let mut cloned = t.clone();
                for (dim, lrec) in cloned.levels.iter_mut() {
                    let cd_list = wd.chunks.remove(&(t_idx, *dim));
                    let be_list = wd.bes.remove(&(t_idx, *dim));
                    let tk_list = wd.ticks.remove(&(t_idx, *dim));
                    let dr_list = wd.dropped.remove(&(t_idx, *dim));
                    let ca_list = wd.carts.remove(&(t_idx, *dim));
                    if cd_list.is_none()
                        && be_list.is_none()
                        && tk_list.is_none()
                        && dr_list.is_none()
                        && ca_list.is_none()
                    {
                        continue;
                    }
                    let d = lrec.deltas.get_or_insert_with(|| {
                        Box::new(CowLevelDeltas {
                            chunk_changes: Box::new([]),
                            be_changes: Box::new([]),
                            inhabited_changes: Box::new([]),
                            chunk_tick_changes: Box::new([]),
                            mob_changes: Vec::new(),
                            mob_order_changed: None,
                            dropped_changes: Box::new([]),
                            dropped_order_changed: None,
                            carts_changes: Box::new([]),
                            carts_order_changed: None,
                            persist_uuid_changes: Box::new([]),
                            persist_raw_changes: Box::new([]),
                        })
                    });
                    if let Some(list) = cd_list {
                        let c_map = sealed_chunk_state.entry(*dim).or_default();
                        let mut v = d.chunk_changes.to_vec();
                        for (pos, delta) in &list {
                            apply_sealed_chunk_delta_to_map(*pos, delta, &wd.sec_pool, c_map);
                            v.push((*pos, c_map.get(pos).map(Arc::clone)));
                        }
                        d.chunk_changes = v.into_boxed_slice();
                    }
                    if let Some(list) = be_list {
                        let mut v = d.be_changes.to_vec();
                        v.extend(list);
                        d.be_changes = v.into_boxed_slice();
                    }
                    if let Some(list) = tk_list {
                        let mut v = d.chunk_tick_changes.to_vec();
                        v.extend(list);
                        d.chunk_tick_changes = v.into_boxed_slice();
                    }
                    if let Some(list) = dr_list {
                        let mut v = d.dropped_changes.to_vec();
                        v.extend(list);
                        d.dropped_changes = v.into_boxed_slice();
                    }
                    if let Some(list) = ca_list {
                        let mut v = d.carts_changes.to_vec();
                        v.extend(list);
                        d.carts_changes = v.into_boxed_slice();
                    }
                }
                patched_holder = Some(cloned);
            }
        }
        let eff_t = patched_holder.as_ref().unwrap_or(t);
        let mut dt = server_tick_to_disk(
            game,
            eff_t,
            prev_tick,
            &mut chunk_caches,
            &mut dropped_caches,
            &mut carts_caches,
            &mut sec_pool,
            omitted_by_tick.get(t_idx),
        );
        if !sealed_spawns_by_tick.is_empty() {
            for (dim_id, dl) in &mut dt.levels {
                if let Some(spawns) = sealed_spawns_by_tick.remove(&(t_idx, dim_id.clone())) {
                    for (id, dm) in spawns {
                        dl.mob_changes.push((id, Some(dm)));
                    }
                }
            }
        }
        ticks.push(dt);
        prev_tick = Some(t);
    }
    DiskServerSegPayload {
        seg_id: seg.seg_id,
        branch_id: seg.branch_id,
        parent_seg_id: seg.parent_seg_id,
        is_keyframe: seg.is_keyframe,
        start_tick: seg.start_tick,
        end_tick: seg.end_tick,
        dim_table,
        sealed_mob_patches_blob,
        section_pool: sec_pool.pool,
        header_chunks,
        header_chunk_block_ticks,
        header_chunk_fluid_ticks,
        header_block_entities,
        header_mobs,
        header_persist_raw,
        header_persist_uuids,
        header_inhabited,
        ticks,
    }
}

pub fn disk_to_server_seg(
    game: &Game<'_>,
    d: &DiskServerSegPayload,
    world_seed: i64,
) -> ServerSegment {
    let decoded_sec_pool: Vec<Arc<Section>> = decode_section_pool_parallel(&d.section_pool);
    let mut header_chunks = HashMap::with_capacity(d.header_chunks.len());
    for (dim_id, list) in &d.header_chunks {
        let dim = Dim::from_id(dim_id);
        let live_map = if game.dim == dim {
            Some(&game.world.chunks)
        } else {
            game.levels.parked.get(&dim).map(|pk| &pk.world.chunks)
        };
        let mut map = FxHashMap::default();
        for (pos, pc) in list {
            if let Some(ch) = disk_to_pooled_chunk(pc, &decoded_sec_pool) {
                let live_opt = live_map.and_then(|m| m.get(pos));
                map.insert(*pos, reuse_or_wrap_decoded_chunk(ch, live_opt));
            }
        }
        header_chunks.insert(dim, Arc::new(map));
    }
    let mut header_chunk_ticks: HashMap<Dim, Arc<HashMap<(i32, i32), Arc<(ChunkTicks, ChunkTicks)>>>> =
        HashMap::new();
    for (dim_id, bt_list) in &d.header_chunk_block_ticks {
        let dim = Dim::from_id(dim_id);
        let bt_map = decode_chunk_ticks_bin(bt_list);
        let mut combined: HashMap<(i32, i32), Arc<(ChunkTicks, ChunkTicks)>> = HashMap::new();
        for (pos, bt) in bt_map {
            combined.insert(pos, Arc::new((bt, ChunkTicks::default())));
        }
        header_chunk_ticks.insert(dim, Arc::new(combined));
    }
    for (dim_id, ft_list) in &d.header_chunk_fluid_ticks {
        let dim = Dim::from_id(dim_id);
        let ft_map = decode_chunk_ticks_bin(ft_list);
        let entry = header_chunk_ticks
            .entry(dim)
            .or_insert_with(|| Arc::new(HashMap::new()));
        let map = Arc::make_mut(entry);
        for (pos, ft) in ft_map {
            if let Some(existing) = map.get_mut(&pos) {
                let mut pair = (**existing).clone();
                pair.1 = ft;
                *existing = Arc::new(pair);
            } else {
                map.insert(pos, Arc::new((ChunkTicks::default(), ft)));
            }
        }
    }
    let mut header_block_entities = HashMap::with_capacity(d.header_block_entities.len());
    for (dim_id, list) in &d.header_block_entities {
        let mut map = HashMap::new();
        for &(pos, ref bn, ref bytes) in list {
            if let Some((_, be)) = decode_be_from_disk(bn, bytes) {
                map.insert((pos[0], pos[1], pos[2]), Arc::new(be));
            }
        }
        header_block_entities.insert(Dim::from_id(dim_id), Arc::new(map));
    }
    let header_mobs = d
        .header_mobs
        .iter()
        .map(|(dim_id, list)| {
            (
                Dim::from_id(dim_id),
                list.iter()
                    .filter_map(|m| disk_full_to_mob(m, game, false).map(Arc::new))
                    .collect(),
            )
        })
        .collect();
    let header_persist_raw = d
        .header_persist_raw
        .iter()
        .map(|(dim_id, list)| {
            (
                Dim::from_id(dim_id),
                Arc::new(
                    list.iter()
                        .filter_map(|(id, bytes)| unpack_tag_bytes(bytes).map(|t| (*id, Arc::new(t))))
                        .collect(),
                ),
            )
        })
        .collect();
    let header_persist_uuids = d
        .header_persist_uuids
        .iter()
        .map(|(dim_id, list)| (Dim::from_id(dim_id), Arc::new(list.iter().copied().collect())))
        .collect();
    let header_inhabited = d
        .header_inhabited
        .iter()
        .map(|(dim_id, list)| (Dim::from_id(dim_id), Arc::new(list.iter().copied().collect())))
        .collect();
    let mut ticks = Vec::with_capacity(d.ticks.len());
    for t in &d.ticks {
        let rec = disk_to_server_tick(game, t, ticks.last(), &decoded_sec_pool, world_seed);
        ticks.push(rec);
    }
    ServerSegment {
        seg_id: d.seg_id,
        branch_id: d.branch_id,
        parent_seg_id: d.parent_seg_id,
        is_keyframe: d.is_keyframe,
        start_tick: d.start_tick,
        end_tick: d.end_tick,
        sealed_mob_patches: d
            .sealed_mob_patches_blob
            .as_ref()
            .map(|(data, raw_len)| RrtlBlob::RamLz4 {
                data: data.clone(),
                raw_len: *raw_len,
            }),
        sealed_full_mobs: None,
        sealed_world_deltas: None,
        sealed_header: None,
        sealed_world_counts: [0; 5],
        dim_table: d.dim_table.iter().map(|s| Dim::from_id(s)).collect(),
        header_chunks,
        header_chunk_meta: HashMap::new(),
        header_chunk_ticks,
        header_block_entities,
        header_mobs,
        header_persist_raw,
        header_persist_uuids,
        header_inhabited,
        ticks,
    }
}

pub fn unloaded_to_disk(game: &Game<'_>, u: &UnloadedChunkJournal) -> DiskServerUnloadedPayload {
    let facts = game.res.facts();
    let mut sec_pool = DiskSectionPoolEncoder::default();
    let encode_entry = |sec_pool: &mut DiskSectionPoolEncoder,
                        dim: Dim,
                        cx: i32,
                        cz: i32,
                        tick: i64,
                        chunk: &Chunk,
                        bes: &[((i32, i32, i32), BlockEntity)],
                        bnames: &[((i32, i32, i32), Tag)],
                        ents: &UnloadedChunkEntities|
     -> DiskUnloadedEntry {
        let be_list = bes
            .iter()
            .map(|&(pos, ref be)| {
                let bn = if pos.1 == horizon_gameplay::minecarts::CART_KEY_Y {
                    "minecraft:chest"
                } else {
                    facts.get(chunk.block(pos.0 & 15, pos.1, pos.2 & 15)).name.as_ref()
                };
                encode_be_for_disk(pos, be, bn)
            })
            .collect();
        DiskUnloadedEntry {
            dim: dim.id().to_owned(),
            cx,
            cz,
            tick,
            chunk: pooled_chunk_to_disk(chunk, sec_pool),
            block_entities: be_list,
            block_names: bnames
                .iter()
                .map(|((x, y, z), t)| ([*x, *y, *z], pack_tag_bytes(t)))
                .collect(),
            entities: entities_bundle_to_disk(game, ents),
        }
    };
    let baselines = u
        .baselines
        .iter()
        .filter(|(key, _)| {
            u.history.contains_key(*key) || u.last_modified_tick.contains_key(*key)
        })
        .filter_map(|(&(dim, cx, cz), b)| {
            let (chunk, bes, bnames, ents) = unpack_chunk_baseline(game, b)?;
            Some(encode_entry(
                &mut sec_pool,
                dim,
                cx,
                cz,
                b.first_seen_tick,
                &chunk,
                &bes,
                &bnames,
                &ents,
            ))
        })
        .collect();
    let last_seen = u
        .last_seen_chunks
        .iter()
        .filter(|(key, _)| u.history.contains_key(*key))
        .map(|(&key @ (dim, cx, cz), ch)| {
            let opt_chunk = if u
                .baselines
                .get(&key)
                .and_then(|b| b.live_chunk())
                .is_some_and(|bc| Arc::ptr_eq(bc, ch))
            {
                None
            } else {
                Some(pooled_chunk_to_disk(ch, &mut sec_pool))
            };
            (dim.id().to_owned(), cx, cz, opt_chunk)
        })
        .collect();
    let last_modified_tick = u
        .last_modified_tick
        .iter()
        .map(|(&(dim, cx, cz), &t)| (dim.id().to_owned(), cx, cz, t))
        .collect();
    let mut history = Vec::new();
    for (&(dim, cx, cz), list) in &u.history {
        for e in list {
            history.push(encode_entry(
                &mut sec_pool,
                dim,
                cx,
                cz,
                e.tick,
                &e.chunk,
                &e.block_entities,
                &e.block_names,
                &e.entities,
            ));
        }
    }
    let unloaded_set = u
        .unloaded_set
        .iter()
        .map(|&(dim, cx, cz)| (dim.id().to_owned(), cx, cz))
        .collect();
    let region_first_seen = u
        .region_first_seen
        .iter()
        .map(|(p, &t)| {
            let rel = p
                .strip_prefix(&game.world_root)
                .map(|r| r.to_string_lossy().into_owned())
                .unwrap_or_else(|_| p.to_string_lossy().into_owned());
            (rel, t)
        })
        .collect();
    DiskServerUnloadedPayload {
        section_pool: sec_pool.pool,
        baselines,
        last_seen,
        last_modified_tick,
        history,
        unloaded_set,
        region_first_seen,
        regions_initialized: u.regions_initialized,
    }
}

pub fn disk_to_unloaded(game: &Game<'_>, d: &DiskServerUnloadedPayload) -> UnloadedChunkJournal {
    let mut out = UnloadedChunkJournal::default();
    let sec_pool = decode_section_pool_parallel(&d.section_pool);
    let decode_bes = |list: &[([i32; 3], String, Vec<u8>)]| -> Vec<((i32, i32, i32), BlockEntity)> {
        list.iter()
            .filter_map(|(_, bn, bytes)| decode_be_from_disk(bn, bytes))
            .collect()
    };
    let decode_bnames = |list: &[([i32; 3], Vec<u8>)]| -> Vec<((i32, i32, i32), Tag)> {
        list.iter()
            .filter_map(|(p, bytes)| unpack_tag_bytes(bytes).map(|t| ((p[0], p[1], p[2]), t)))
            .collect()
    };
    for e in &d.baselines {
        if let Some(ch) = disk_to_pooled_chunk(&e.chunk, &sec_pool) {
            out.baselines.insert(
                (Dim::from_id(&e.dim), e.cx, e.cz),
                ChunkBaseline {
                    first_seen_tick: e.tick,
                    data: BaselineData::Live {
                        chunk: Arc::new(ch),
                        block_entities: decode_bes(&e.block_entities),
                        block_names: decode_bnames(&e.block_names),
                        entities: disk_to_unloaded_entities(game, &e.entities),
                    },
                },
            );
        }
    }
    for (dim, cx, cz, opt_dc) in &d.last_seen {
        let key = (Dim::from_id(dim), *cx, *cz);
        let chunk_arc = match opt_dc {
            Some(dc) => disk_to_pooled_chunk(dc, &sec_pool).map(Arc::new),
            None => out
                .baselines
                .get(&key)
                .and_then(|b| b.live_chunk())
                .map(Arc::clone),
        };
        if let Some(ch) = chunk_arc {
            out.last_seen_chunks.insert(key, ch);
        }
    }
    for (dim, cx, cz, t) in &d.last_modified_tick {
        out.last_modified_tick
            .insert((Dim::from_id(dim), *cx, *cz), *t);
    }
    for e in &d.history {
        if let Some(ch) = disk_to_pooled_chunk(&e.chunk, &sec_pool) {
            out.history
                .entry((Dim::from_id(&e.dim), e.cx, e.cz))
                .or_default()
                .push(ChunkHistoryEntry {
                    tick: e.tick,
                    chunk: Arc::new(ch),
                    block_entities: decode_bes(&e.block_entities),
                    block_names: decode_bnames(&e.block_names),
                    entities: disk_to_unloaded_entities(game, &e.entities),
                });
        }
    }
    for (dim, cx, cz) in &d.unloaded_set {
        out.unloaded_set.insert((Dim::from_id(dim), *cx, *cz));
    }
    for (rel, t) in &d.region_first_seen {
        let p = Path::new(rel);
        let full = if p.is_absolute() {
            PathBuf::from(rel)
        } else {
            game.world_root.join(rel)
        };
        out.region_first_seen.insert(full, *t);
    }
    out.regions_initialized = d.regions_initialized;
    out
}
