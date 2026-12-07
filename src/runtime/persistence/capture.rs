use super::super::{
    Dim, Game,
};
use super::det_rng::*;
use super::persistence::{save_checkpoint_to_disk, save_slot_to_disk_with_facts};
use super::scrub_perf::*;
use super::snapshots::*;
use super::storage::is_slot_storage_writable;
use super::types::*;
use horizon_client::{
    chunk::Chunk,
    cooldowns::Cooldowns,
    fast_hash::FxHashMap,
    lan::guest::SavedBody,
    save::read_dat,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::ChunkPos,
    ticks::ChunkTicks,
};
use horizon_world::{ground_support::GroundState, level::Ticks};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

type CachedTraderDiskEntry = (
    PathBuf,
    Option<(u64, std::time::SystemTime)>,
    Option<Vec<u8>>,
    Option<Tag>,
);

std::thread_local! {
    static CACHED_TRADER_DISK: RefCell<Option<CachedTraderDiskEntry>> =
        const { RefCell::new(None) };
}

fn cached_trader_disk_state(world_root: &Path) -> (Option<Vec<u8>>, Option<Tag>) {
    let path = trader_dat_path(world_root);
    let stamp = fs::metadata(&path)
        .ok()
        .and_then(|m| m.modified().ok().map(|t| (m.len(), t)));
    CACHED_TRADER_DISK.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some((p, st, bytes, tag)) = cache.as_ref()
            && *p == path
            && *st == stamp
        {
            return (bytes.clone(), tag.clone());
        }
        let (bytes, tag) = if stamp.is_some() {
            let raw = fs::read(&path).ok();
            let parsed = raw.as_ref().and_then(|_| read_dat(&path));
            (raw, parsed)
        } else {
            (None, None)
        };
        *cache = Some((path, stamp, bytes.clone(), tag.clone()));
        (bytes, tag)
    })
}

pub fn capture_trader_snapshot(game: &Game<'_>) -> (Option<Vec<u8>>, Option<Tag>, bool) {
    let live_tag = game.creatures.trader.to_save();
    let dirty = live_tag.is_some();
    let (disk_bytes, disk_tag) = cached_trader_disk_state(&game.world_root);
    let tag = live_tag.or(disk_tag);
    (disk_bytes, tag, dirty)
}

pub fn snapshot_stopwatches_elapsed(sw: &Stopwatches) -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    for id in sw.ids() {
        if let Some(secs) = sw.elapsed_seconds(&id) {
            out.insert(id, (secs * 1000.0).round() as i64);
        }
    }
    out
}

pub fn restore_stopwatches_elapsed(
    world_root: &Path,
    elapsed: &BTreeMap<String, i64>,
) -> Stopwatches {
    if elapsed.is_empty() {
        return Stopwatches::default();
    }
    let tmp_root = world_root.join("rreturn").join(".scrub_sw_tmp");
    let dat_path = tmp_root.join("data/minecraft/stopwatches.dat");
    if let Some(parent) = dat_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let map: horizon_core::nbt::Compound = elapsed
        .iter()
        .map(|(k, &ms)| (k.as_str().into(), Tag::Long(ms)))
        .collect();
    let tag = Tag::compound([
        ("data", Tag::compound([("stopwatches", Tag::Compound(map))])),
        ("DataVersion", Tag::Int(horizon_core::version::DATA_VERSION)),
    ]);
    let restored = if write_dat(&dat_path, tag).is_ok() {
        Stopwatches::load(&tmp_root)
    } else {
        Stopwatches::default()
    };
    let _ = fs::remove_dir_all(&tmp_root);
    restored
}

pub fn capture_chunk_ticks(
    chunks: &FxHashMap<(i32, i32), Arc<Chunk>>,
    ticks: &Ticks,
) -> HashMap<(i32, i32), (ChunkTicks, ChunkTicks)> {
    if ticks.blocks.count() == 0 && ticks.fluids.count() == 0 {
        return HashMap::new();
    }
    let mut out = HashMap::new();
    for &(cx, cz) in chunks.keys() {
        let cpos = ChunkPos::new(cx, cz);
        let b = ticks.blocks.chunk(cpos);
        let f = ticks.fluids.chunk(cpos);
        if b.is_some_and(|t| t.count() > 0) || f.is_some_and(|t| t.count() > 0) {
            out.insert(
                (cx, cz),
                (
                    b.cloned().unwrap_or_default(),
                    f.cloned().unwrap_or_default(),
                ),
            );
        }
    }
    out
}

pub fn try_backup_offline_files(world_root: &Path) -> std::io::Result<HashMap<PathBuf, Vec<u8>>> {
    let mut map = HashMap::new();
    fn walk_dir(dir: &Path, map: &mut HashMap<PathBuf, Vec<u8>>) -> std::io::Result<()> {
        if !dir.exists() {
            return Ok(());
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let p = entry.path();
            if p.is_dir() {
                walk_dir(&p, map)?;
            } else if p.is_file() {
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                if ext == "dat" || ext == "json" {
                    let bytes = fs::read(&p)?;
                    map.insert(p, bytes);
                }
            }
        }
        Ok(())
    }
    walk_dir(&world_root.join("data"), &mut map)?;
    walk_dir(&world_root.join("dimensions"), &mut map)?;
    walk_dir(&world_root.join("players"), &mut map)?;
    walk_dir(&world_root.join("generated"), &mut map)?;
    Ok(map)
}

pub fn backup_offline_files(world_root: &Path) -> HashMap<PathBuf, Vec<u8>> {
    try_backup_offline_files(world_root).unwrap_or_default()
}

pub fn promote_world_block_entity_tickers(world: &mut horizon_client::world::World) {
    if world.block_entities.has_states() {
        let _ = world.block_entities.tickers(|p| {
            world
                .chunks
                .get(&(p.0 >> 4, p.2 >> 4))
                .map_or(0, |c| c.block(p.0 & 15, p.1, p.2 & 15).0)
        });
    }
}

pub fn capture_be_tick_meta(
    world: &horizon_client::world::World,
) -> (Vec<(i32, i32, i32)>, Vec<(i32, i32, i32)>) {
    let slots = world.block_entities.ticker_slots();
    let mut order = Vec::with_capacity(slots.len());
    let mut asleep = Vec::new();
    let mut seen_asleep = HashSet::new();
    for &(pos, _) in slots.iter() {
        order.push(pos);
        if world.block_entities.is_asleep(&pos) && seen_asleep.insert(pos) {
            asleep.push(pos);
        }
    }
    let mut extra_asleep: Vec<(i32, i32, i32)> = world
        .block_entities
        .keys()
        .copied()
        .filter(|p| !seen_asleep.contains(p) && world.block_entities.is_asleep(p))
        .collect();
    if !extra_asleep.is_empty() {
        extra_asleep.sort_unstable();
        asleep.extend(extra_asleep);
    }
    (order, asleep)
}

pub fn capture_level_snapshot(game: &Game<'_>, dim: Dim) -> LevelSnapshot {
    capture_level_snapshot_opts(game, dim, true)
}

pub fn capture_level_snapshot_in_memory(game: &Game<'_>, dim: Dim) -> LevelSnapshot {
    capture_level_snapshot_opts(game, dim, false)
}

fn capture_level_snapshot_opts(game: &Game<'_>, dim: Dim, read_disk_raids: bool) -> LevelSnapshot {
    capture_level_snapshot_cow(game, dim, read_disk_raids).0
}

pub fn cow_capture_chunks(
    dim: Dim,
    chunk_map: &horizon_client::chunk_map::ChunkMap,
) -> (Arc<FxHashMap<(i32, i32), Arc<Chunk>>>, Option<(u64, u64)>, bool) {
    let cursor = chunk_map.touch_cursor();
    let live_len = chunk_map.len();
    let (arc, reused) = CAPTURE_COW_CACHE.with(|cell| {
        let mut cache_map = cell.borrow_mut();
        let entry = cache_map.entry(dim).or_default();
        if let (Some(cached_arc), Some(prev_cursor)) = (&entry.chunks, entry.chunk_cursor)
            && let Some(iter) = chunk_map.touched_since(prev_cursor)
        {
            let touched: Vec<(i32, i32)> = iter.copied().collect();
            if touched.is_empty() && cached_arc.len() == live_len {
                entry.chunk_cursor = Some(cursor);
                return (Arc::clone(cached_arc), true);
            }
            let mut next = (**cached_arc).clone();
            for key in touched {
                if let Some(ch) = chunk_map.get(&key) {
                    next.insert(key, Arc::clone(ch));
                } else {
                    next.remove(&key);
                }
            }
            if next.len() == live_len {
                let arc = Arc::new(next);
                entry.chunks = Some(Arc::clone(&arc));
                entry.chunk_cursor = Some(cursor);
                return (arc, false);
            }
        }
        let fresh: FxHashMap<(i32, i32), Arc<Chunk>> =
            chunk_map.iter().map(|(&k, c)| (k, Arc::clone(c))).collect();
        let arc = Arc::new(fresh);
        entry.chunks = Some(Arc::clone(&arc));
        entry.chunk_cursor = Some(cursor);
        (arc, false)
    });
    (arc, Some(cursor), reused)
}

pub fn cow_capture_join<T: Clone, const DIRECT: bool>(
    slot: &mut Option<(ListStamp, Arc<JoinList<T, DIRECT>>)>,
    live: &JoinList<T, DIRECT>,
    reused_count: &mut usize,
) -> (Arc<JoinList<T, DIRECT>>, Option<ListStamp>) {
    let stamp = live.stamp();
    if let Some((cached_stamp, cached_arc)) = slot
        && *cached_stamp == stamp
    {
        *reused_count += 1;
        return (Arc::clone(cached_arc), Some(stamp));
    }
    let arc = Arc::new(live.clone());
    *slot = Some((stamp, Arc::clone(&arc)));
    (arc, Some(stamp))
}

fn capture_level_snapshot_cow(
    game: &Game<'_>,
    dim: Dim,
    read_disk_raids: bool,
) -> (LevelSnapshot, bool, usize, u64, u64) {
    let t_ch_0 = std::time::Instant::now();
    let raids_dat = if read_disk_raids {
        fs::read(raids_dat_path(&game.world_root, dim)).ok()
    } else {
        None
    };
    let raids_mem = Some(game.raiding.raids.clone());
    let raid_runtime = capture_raiding_runtime(&game.raiding, dim);
    let (chunks_arc, chunks_touch_cursor, chunks_reused) =
        cow_capture_chunks(dim, &game.world.chunks);
    let t_be_0 = std::time::Instant::now();
    let mut be_attachments = Vec::new();
    if !game.world.block_entities.is_empty() {
        for &(cx, cz) in chunks_arc.keys() {
            be_attachments.extend(game.world.block_entities.chunk_attachments(cx, cz));
        }
    }
    let chunk_ticks_map = capture_chunk_ticks(&chunks_arc, &game.block_ticks);
    let chunk_ticks = if chunk_ticks_map.is_empty() {
        empty_chunk_ticks_arc()
    } else {
        Arc::new(chunk_ticks_map)
    };
    let (block_entity_ticker_order, block_entity_asleep) = if game.world.block_entities.is_empty()
    {
        (Vec::new(), Vec::new())
    } else {
        capture_be_tick_meta(&game.world)
    };
    let block_entities = if game.world.block_entities.is_empty() {
        empty_bes_arc()
    } else {
        Arc::new((&*game.world.block_entities).clone())
    };
    let has_playing_jukebox = block_entities.values().any(|be| {
        matches!(be, horizon_client::containers::BlockEntity::Jukebox(j) if j.playing)
    });
    let block_names = if game.world.block_names.is_empty() {
        empty_block_names_arc()
    } else {
        Arc::new(game.world.block_names.clone())
    };
    let inhabited = if game.world.inhabited.is_empty() {
        empty_inhabited_arc()
    } else {
        Arc::new(game.world.inhabited.clone())
    };
    let be_ns = t_be_0.elapsed().as_nanos().min(u64::MAX as u128) as u64;
    let t_ch = t_ch_0.elapsed();

    let t_ent_0 = std::time::Instant::now();
    let registry = game.pack.assets.registry;
    let tridents = game
        .tridents
        .iter()
        .map(|t| {
            let uuid = game.persist.uuids.get(&t.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&t.id);
            TridentSnapshot {
                join: t.join,
                id: t.id,
                nbt: t.to_nbt(uuid, registry, raw),
                previous: t.previous,
                in_ground_time: t.in_ground_time,
                no_physics: t.no_physics,
                owner: t.owner,
                guest: t.guest,
            }
        })
        .collect();
    let rockets = game
        .rockets
        .iter()
        .map(|r| {
            let uuid = game.persist.uuids.get(&r.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&r.id);
            RocketSnapshot {
                id: r.id,
                nbt: r.to_nbt(uuid, None, raw),
                attached: r.attached,
                guest: r.guest,
                owner: r.owner,
                attached_to: r.attached_to,
            }
        })
        .collect();
    let breath_clouds = game
        .breath_clouds
        .iter()
        .map(|c| {
            let uuid = game.persist.uuids.get(&c.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&c.id);
            BreathSnapshot {
                id: c.id,
                nbt: super::super::potions::potion_cloud_to_nbt(c, uuid, raw),
                at: c.at,
                motion: c.motion,
                radius: c.radius,
                age: c.age,
                duration: c.duration,
                from_dragon: c.from_dragon,
                potion_none: c.potion.is_none(),
                victims: c.victims.clone(),
            }
        })
        .collect();

    let mut ent_reused = 0usize;
    let t_mb_0 = std::time::Instant::now();
    let (
        (mobs, st_mobs),
        (dropped, st_dropped),
        (orbs, st_orbs),
        (projectiles, st_proj),
        (boats, st_boats),
        (carts, st_carts),
        (tnts, st_tnts),
        (falling, st_falling),
        (paintings, st_paint),
        (item_frames, st_frames),
        (armor_stands, st_stands),
        (cushions, st_cush),
        (crystals, st_cryst),
    ) = CAPTURE_COW_CACHE.with(|cell| {
        let mut map = cell.borrow_mut();
        let entry = map.entry(dim).or_default();
        (
            cow_capture_join(&mut entry.mobs, &game.mobs, &mut ent_reused),
            cow_capture_join(&mut entry.dropped, &game.dropped, &mut ent_reused),
            cow_capture_join(&mut entry.orbs, &game.orbs, &mut ent_reused),
            cow_capture_join(
                &mut entry.projectiles,
                &game.creatures.projectiles,
                &mut ent_reused,
            ),
            cow_capture_join(&mut entry.boats, &game.boats, &mut ent_reused),
            cow_capture_join(&mut entry.carts, &game.carts, &mut ent_reused),
            cow_capture_join(&mut entry.tnts, &game.tnts, &mut ent_reused),
            cow_capture_join(&mut entry.falling, &game.falling, &mut ent_reused),
            cow_capture_join(&mut entry.paintings, &game.paintings, &mut ent_reused),
            cow_capture_join(&mut entry.item_frames, &game.item_frames, &mut ent_reused),
            cow_capture_join(&mut entry.armor_stands, &game.armor_stands, &mut ent_reused),
            cow_capture_join(&mut entry.cushions, &game.cushions, &mut ent_reused),
            cow_capture_join(&mut entry.crystals, &game.crystals, &mut ent_reused),
        )
    });
    let t_mb = t_mb_0.elapsed();
    let t_ent = t_ent_0.elapsed();
    let entities_ns = t_ent.as_nanos().min(u64::MAX as u128) as u64;
    record_raw_capture_sub_perf(
        t_ch.as_micros() as u64,
        t_mb.as_micros() as u64,
        t_ent.as_micros() as u64,
    );

    let snap = LevelSnapshot {
        chunks: chunks_arc,
        chunks_touch_cursor,
        block_entities,
        block_entity_ticker_order,
        block_entity_asleep,
        block_names,
        be_attachments,
        world_attachments: game.world.attachments.clone(),
        chest_openers: game
            .world
            .chest_openers
            .iter()
            .map(|(&k, &v)| (k, v))
            .collect(),
        border: game.border.clone(),
        shulker_anims: game
            .be_anims
            .shulkers
            .iter()
            .map(|(&k, v)| (k, v.clone()))
            .collect(),
        gateway_anims: game
            .be_anims
            .gateway_servers
            .iter()
            .map(|(&k, &v)| (k, v))
            .collect(),
        fangs: Arc::new(game.fangs.list.clone()),
        ominous_spawners: game
            .ominous_spawners
            .iter()
            .map(|s| {
                (
                    s.id,
                    horizon_client::entity_nbt::ominous_item_spawner_to_nbt(
                        &s.item,
                        Vec3::new(s.position[0], s.position[1], s.position[2]),
                        s.spawn_item_after,
                        s.uuid,
                        s.raw.as_deref(),
                    ),
                )
            })
            .collect(),
        portals_entities: game.portals.entities.clone(),
        lectern_pulses: game.lectern_pulses.clone(),
        lid_openers: game.lid_openers.clone(),
        inhabited,
        end_clock: game.world.end_clock,
        random: game.world.random.clone(),
        forced_chunks: game.streaming.forced.clone(),
        chunk_ticks,
        random_tick_value: game.block_ticks.random_tick_value,
        comparator_outputs: game.block_ticks.comparator_outputs.clone(),
        torch_toggles: game.block_ticks.torch_toggles.clone(),
        moving_pistons: game.block_ticks.moving_pistons.clone(),
        piston_pushes: game.block_ticks.piston_pushes.clone(),
        block_events: game.block_ticks.block_events.clone(),
        hoppers: game.hoppers.clone(),
        mobs,
        dropped,
        orbs,
        projectiles,
        boats,
        carts,
        tnts,
        falling,
        paintings,
        item_frames,
        armor_stands,
        cushions,
        others: Arc::new(game.others.clone()),
        crystals,
        join_stamps: [
            st_mobs, st_dropped, st_orbs, st_proj, st_boats, st_carts, st_tnts, st_falling,
            st_paint, st_frames, st_stands, st_cush, st_cryst,
        ],
        has_playing_jukebox,
        dragon: game.dragon.as_ref().map(DragonSnapshot::from_live),
        tridents,
        rockets,
        breath_clouds,
        thrown_potions: game.potions.rreturn_capture_thrown(),
        knot_ids: game.knot_ids.clone(),
        persist_uuids: (*game.persist.uuids).clone(),
        persist_raw: game.persist.raw.clone(),
        persist_passenger_slots: game.persist.passenger_slots.clone(),
        raids_dat,
        raids_mem,
        raid_runtime,
        last_hurt_by_player: game.last_hurt_by_player.clone(),
        love_cause: game.love_cause.clone(),
        died: game.died.iter().copied().collect(),
    };
    (snap, chunks_reused, ent_reused, be_ns, entities_ns)
}

