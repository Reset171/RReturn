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

fn capture_trader_snapshot(game: &Game<'_>) -> (Option<Vec<u8>>, Option<Tag>, bool) {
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

fn capture_be_tick_meta(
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

fn cow_capture_chunks(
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

fn cow_capture_join<T: Clone, const DIRECT: bool>(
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

pub fn capture_parked_snapshot(
    game: &Game<'_>,
    dim: Dim,
    p: &crate::game::levels::Parked,
) -> LevelSnapshot {
    capture_parked_snapshot_opts(game, dim, p, true)
}

pub fn capture_parked_snapshot_in_memory(
    game: &Game<'_>,
    dim: Dim,
    p: &crate::game::levels::Parked,
) -> LevelSnapshot {
    capture_parked_snapshot_opts(game, dim, p, false)
}

fn capture_parked_snapshot_opts(
    game: &Game<'_>,
    dim: Dim,
    p: &crate::game::levels::Parked,
    read_disk_raids: bool,
) -> LevelSnapshot {
    capture_parked_snapshot_cow(game, dim, p, read_disk_raids).0
}

fn capture_parked_snapshot_cow(
    game: &Game<'_>,
    dim: Dim,
    p: &crate::game::levels::Parked,
    read_disk_raids: bool,
) -> (LevelSnapshot, bool, usize, u64, u64) {
    let raids_dat = if read_disk_raids {
        fs::read(raids_dat_path(&game.world_root, dim)).ok()
    } else {
        None
    };
    let raids_mem = Some(p.raiding.raids.clone());
    let mut raid_runtime = capture_raiding_runtime(&p.raiding, dim);
    raid_runtime.omen_position = game.raiding.omen_position;
    raid_runtime.omen_loaded = game.raiding.omen_loaded;
    let (chunks_arc, chunks_touch_cursor, chunks_reused) = cow_capture_chunks(dim, &p.world.chunks);
    let t_be_0 = std::time::Instant::now();
    let mut be_attachments = Vec::new();
    if !p.world.block_entities.is_empty() {
        for &(cx, cz) in chunks_arc.keys() {
            be_attachments.extend(p.world.block_entities.chunk_attachments(cx, cz));
        }
    }
    let chunk_ticks_map = capture_chunk_ticks(&chunks_arc, &p.block_ticks);
    let chunk_ticks = if chunk_ticks_map.is_empty() {
        empty_chunk_ticks_arc()
    } else {
        Arc::new(chunk_ticks_map)
    };
    let (block_entity_ticker_order, block_entity_asleep) = if p.world.block_entities.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        capture_be_tick_meta(&p.world)
    };
    let block_entities = if p.world.block_entities.is_empty() {
        empty_bes_arc()
    } else {
        Arc::new((&*p.world.block_entities).clone())
    };
    let has_playing_jukebox = block_entities.values().any(|be| {
        matches!(be, horizon_client::containers::BlockEntity::Jukebox(j) if j.playing)
    });
    let block_names = if p.world.block_names.is_empty() {
        empty_block_names_arc()
    } else {
        Arc::new(p.world.block_names.clone())
    };
    let inhabited = if p.world.inhabited.is_empty() {
        empty_inhabited_arc()
    } else {
        Arc::new(p.world.inhabited.clone())
    };
    let be_ns = t_be_0.elapsed().as_nanos().min(u64::MAX as u128) as u64;

    let t_ent_0 = std::time::Instant::now();
    let registry = game.pack.assets.registry;
    let tridents = p
        .tridents
        .iter()
        .map(|t| {
            let uuid = p.persist.uuids.get(&t.id).copied().unwrap_or([0; 4]);
            let raw = p.persist.raw.get(&t.id);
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
    let rockets = p
        .rockets
        .iter()
        .map(|r| {
            let uuid = p.persist.uuids.get(&r.id).copied().unwrap_or([0; 4]);
            let raw = p.persist.raw.get(&r.id);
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
    let breath_clouds = p
        .breath_clouds
        .iter()
        .map(|c| {
            let uuid = p.persist.uuids.get(&c.id).copied().unwrap_or([0; 4]);
            let raw = p.persist.raw.get(&c.id);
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
            cow_capture_join(&mut entry.mobs, &p.mobs, &mut ent_reused),
            cow_capture_join(&mut entry.dropped, &p.dropped, &mut ent_reused),
            cow_capture_join(&mut entry.orbs, &p.orbs, &mut ent_reused),
            cow_capture_join(&mut entry.projectiles, &p.projectiles, &mut ent_reused),
            cow_capture_join(&mut entry.boats, &p.boats, &mut ent_reused),
            cow_capture_join(&mut entry.carts, &p.carts, &mut ent_reused),
            cow_capture_join(&mut entry.tnts, &p.tnts, &mut ent_reused),
            cow_capture_join(&mut entry.falling, &p.falling, &mut ent_reused),
            cow_capture_join(&mut entry.paintings, &p.paintings, &mut ent_reused),
            cow_capture_join(&mut entry.item_frames, &p.item_frames, &mut ent_reused),
            cow_capture_join(&mut entry.armor_stands, &p.armor_stands, &mut ent_reused),
            cow_capture_join(&mut entry.cushions, &p.cushions, &mut ent_reused),
            cow_capture_join(&mut entry.crystals, &p.crystals, &mut ent_reused),
        )
    });
    let entities_ns = t_ent_0.elapsed().as_nanos().min(u64::MAX as u128) as u64;

    let snap = LevelSnapshot {
        chunks: chunks_arc,
        chunks_touch_cursor,
        block_entities,
        block_entity_ticker_order,
        block_entity_asleep,
        block_names,
        be_attachments,
        world_attachments: p.world.attachments.clone(),
        chest_openers: p
            .world
            .chest_openers
            .iter()
            .map(|(&k, &v)| (k, v))
            .collect(),
        border: p.border.clone(),
        shulker_anims: p
            .anims
            .shulkers
            .iter()
            .map(|(&k, v)| (k, v.clone()))
            .collect(),
        gateway_anims: p
            .anims
            .gateway_servers
            .iter()
            .map(|(&k, &v)| (k, v))
            .collect(),
        fangs: Arc::new(p.fangs.list.clone()),
        ominous_spawners: p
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
        portals_entities: p.portal_states.clone(),
        lectern_pulses: p.lectern_pulses.clone(),
        lid_openers: p.lid_openers.clone(),
        inhabited,
        end_clock: p.world.end_clock,
        random: p.world.random.clone(),
        forced_chunks: p.streaming.forced.clone(),
        chunk_ticks,
        random_tick_value: p.block_ticks.random_tick_value,
        comparator_outputs: p.block_ticks.comparator_outputs.clone(),
        torch_toggles: p.block_ticks.torch_toggles.clone(),
        moving_pistons: p.block_ticks.moving_pistons.clone(),
        piston_pushes: p.block_ticks.piston_pushes.clone(),
        block_events: p.block_ticks.block_events.clone(),
        hoppers: p.hoppers.clone(),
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
        others: Arc::new(p.others.clone()),
        crystals,
        join_stamps: [
            st_mobs, st_dropped, st_orbs, st_proj, st_boats, st_carts, st_tnts, st_falling,
            st_paint, st_frames, st_stands, st_cush, st_cryst,
        ],
        has_playing_jukebox,
        dragon: p.dragon.as_ref().map(DragonSnapshot::from_live),
        tridents,
        rockets,
        breath_clouds,
        thrown_potions: ThrownPotionsSnapshot::default(),
        knot_ids: p.knot_ids.clone(),
        persist_uuids: (*p.persist.uuids).clone(),
        persist_raw: p.persist.raw.clone(),
        persist_passenger_slots: p.persist.passenger_slots.clone(),
        raids_dat,
        raids_mem,
        raid_runtime,
        last_hurt_by_player: HashMap::new(),
        love_cause: HashMap::new(),
        died: Default::default(),
    };
    (snap, chunks_reused, ent_reused, be_ns, entities_ns)
}

pub fn create_checkpoint_on_server(game: &mut Game<'_>, requester: Option<u128>) -> bool {
    create_slot_checkpoint_on_server(game, requester, "default")
}

pub fn capture_guests_snapshot(game: &Game<'_>) -> (HashMap<u128, GuestSnapshot>, Vec<u128>) {
    let mut guests = HashMap::new();
    let mut online = Vec::new();
    if let Some(host) = &game.lan {
        for g in host.hub.guests.iter().filter(|g| g.placed) {
            online.push(g.uuid);
            let motion = g.motion.as_deref();
            let (
                velocity,
                absorption,
                exhaustion,
                food_timer,
                fire_ticks,
                air,
                fall_distance,
                ticks_frozen,
                ground,
            ) = match motion {
                Some(m) => (
                    m.velocity,
                    m.health.absorption(),
                    m.health.food.exhaustion,
                    m.health.food.timer,
                    m.fire_ticks,
                    m.air,
                    m.fall_distance,
                    m.ticks_frozen,
                    m.ground,
                ),
                None => {
                    let body = g.loaded_body.unwrap_or(SavedBody {
                        invulnerable: false,
                        invulnerable_time: 0,
                        fire_ticks: -20,
                        air: 300,
                        fall_distance: 0.0,
                        velocity: [0.0, 0.0, 0.0],
                        food_exhaustion: 0.0,
                        food_tick_timer: 0,
                        ticks_frozen: 0,
                    });
                    (
                        Vec3::new(body.velocity[0], body.velocity[1], body.velocity[2]),
                        g.saved_absorption.unwrap_or(0.0),
                        body.food_exhaustion,
                        body.food_tick_timer,
                        body.fire_ticks,
                        body.air,
                        body.fall_distance,
                        body.ticks_frozen,
                        GroundState {
                            on_ground: g.on_ground,
                            ..Default::default()
                        },
                    )
                }
            };
            let is_owner = host.owner.as_ref().is_some_and(|o| o.uuid == g.uuid)
                || host.hub.guests.len() == 1;
            let (shield_cd, cooldowns, stats, hook) = match host.play.get(&g.conn) {
                Some(p) => (
                    p.shield_cooldown,
                    p.cooldowns.clone(),
                    p.stats.values.clone(),
                    p.hook.as_ref().map(|h| {
                        let (nibble, time_lured, time_hooked, fish_angle, open_water, bobbing) =
                            h.rreturn_fishing_state();
                        HookSnapshot {
                            id: h.id(),
                            position: [h.position.x, h.position.y, h.position.z],
                            previous: [h.previous.x, h.previous.y, h.previous.z],
                            velocity: h.rreturn_velocity(),
                            rng_state: h.random.state(),
                            nibble,
                            time_until_lured: time_lured,
                            time_until_hooked: time_hooked,
                            fish_angle,
                            open_water,
                            state_bobbing: bobbing,
                        }
                    }),
                ),
                None => (0, Cooldowns::default(), BTreeMap::new(), None),
            };
            let shield_cooldown = if is_owner && shield_cd == 0 {
                game.shield_cooldown
            } else {
                shield_cd
            };
            let hook = hook.or_else(|| {
                if is_owner {
                    game.hook.as_ref().map(|h| {
                        let (nibble, time_lured, time_hooked, fish_angle, open_water, bobbing) =
                            h.rreturn_fishing_state();
                        HookSnapshot {
                            id: h.id(),
                            position: [h.position.x, h.position.y, h.position.z],
                            previous: [h.previous.x, h.previous.y, h.previous.z],
                            velocity: h.rreturn_velocity(),
                            rng_state: h.random.state(),
                            nibble,
                            time_until_lured: time_lured,
                            time_until_hooked: time_hooked,
                            fish_angle,
                            open_water,
                            state_bobbing: bobbing,
                        }
                    })
                } else {
                    None
                }
            });
            let effects = g.effects.list.clone();
            let effects_tick_count = g.effects.tick_count;
            let effects_changes = g.effects.changes;
            guests.insert(
                g.uuid,
                GuestSnapshot {
                    uuid: g.uuid,
                    dimension: g.dimension.clone(),
                    position: g.position,
                    velocity,
                    yaw: g.yaw,
                    pitch: g.pitch,
                    head_yaw: g.head_yaw,
                    on_ground: g.on_ground,
                    ground,
                    game_mode: g.game_mode,
                    previous_game_mode: g.previous_game_mode,
                    flying: g.abilities.flying,
                    flying_speed: g.abilities.flying_speed,
                    allow_flight: g.abilities.may_fly,
                    sprinting: g.sprinting,
                    sneaking: g.sneaking,
                    fall_flying: g.fall_flying,
                    sleeping: g.sleeping,
                    shoulders: g.shoulders,
                    living_flags: g.living_flags,
                    stuck: g.stuck,
                    bed: g.bed,
                    sleep_timer: g.sleep_timer,
                    vehicle: g.vehicle,
                    vehicle_order: g.vehicle_order,
                    vehicle_good: g.vehicle_good,
                    spawn: g.spawn,
                    respawn_elsewhere: g.respawn_elsewhere.clone(),
                    last_death: g.last_death.clone(),
                    health: g.health,
                    absorption,
                    food: g.food,
                    saturation: g.saturation,
                    exhaustion,
                    food_timer,
                    fire_ticks,
                    air,
                    ticks_frozen,
                    fall_distance,
                    xp_level: g.xp_level,
                    xp_progress: g.xp_progress,
                    xp_total: g.xp_total,
                    xp_seed: g.xp_seed,
                    inventory: g.inventory.clone(),
                    armor: g.armor.clone(),
                    offhand: g.offhand.clone(),
                    carried: g.carried.clone(),
                    ender_items: g.ender_items.clone(),
                    selected: g.selected,
                    craft_grid: g.craft_grid.clone(),
                    craft_result: g.craft_result.clone(),
                    effects,
                    effects_tick_count,
                    effects_changes,
                    shield_cooldown,
                    cooldowns,
                    recipe_book: g.recipe_book.clone(),
                    advancements: g.advancements.clone(),
                    stats,
                    seen_credits: g.seen_credits,
                    post_effects: g.post_effects.clone(),
                    attachments: g.attachments.clone(),
                    saved: g.saved.clone(),
                    hook,
                    motion: motion.cloned(),
                    play_continuity: None,
                },
            );
        }
    }
    (guests, online)
}

pub fn capture_timeline_snapshot_in_memory(game: &Game<'_>) -> Arc<TimelineSnapshot> {
    let (guests, online) = capture_guests_snapshot(game);
    let mut levels = HashMap::new();
    levels.insert(game.dim, capture_level_snapshot_in_memory(game, game.dim));
    for (&dim, parked) in &game.levels.parked {
        levels.insert(dim, capture_parked_snapshot_in_memory(game, dim, parked));
    }
    let (trader_dat, trader_tag, trader_dirty) = capture_trader_snapshot(game);
    let (anchor_set, policy) = with_state(|st| {
        let anchors: HashSet<u128> = resolve_anchors(&st.anchor, &online, game.world.game_time, None)
            .into_iter()
            .collect();
        (anchors, st.policy)
    });

    Arc::new(TimelineSnapshot {
        anchor_ids: anchor_set,
        policy,
        game_time: game.world.game_time,
        day_time: game.world.day_time,
        weather: game.world.weather,
        health_rules: game.world.health_rules,
        rules: Arc::new(game.ui.rules.clone()),
        border: game.border.clone(),
        bossbars: game.bosses.bars.pack(),
        sculk_tracker: game.sculk.tracker,
        sculk_darkness: game.sculk.darkness,
        dragon_fight_dat: None,
        fight_tag: Some(game.fight.rreturn_pack()),
        trader_dat,
        trader_tag,
        rand_sequences: Arc::new(game.rand_sequences.clone()),
        region_files: HashSet::new(),
        difficulty: game.ui.difficulty,
        difficulty_locked: game.level.difficulty_locked,
        clock_rate: game.clock.rate(),
        clock_frozen: game.clock.frozen(),
        time_rate: game.ui.clock.rate,
        time_partial: game.ui.clock.partial,
        time_paused: game.ui.clock.paused,
        command_clocks: game.ui.command_clocks.clone(),
        world_spawn: game.level.world_spawn,
        world_spawn_angle: game.level.world_spawn_angle,
        next_entity: game.next_entity,
        ticked_entities_through: game.ticked_entities_through,
        ordered_state: game.rreturn_capture_ordered_state(),
        cat_tick: game.creatures.cat.next_tick,
        phantom_tick: game.stats.rreturn_phantom_tick(),
        patrol_next_tick: game.rreturn_patrol_next_tick(),
        trader_tick_delay: current_trader_tick_delay(),
        trader_dirty,
        village_siege: current_village_siege(),
        player_extra: game.level.player_extra.clone(),
        shoulder_time: game.creatures.shoulder_time.clone(),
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
        end_gateway_cooldowns: game.end.rreturn_gateway_cooldowns(),
        lectern_pulses: game.lectern_pulses.clone(),
        player_beds: game.player_beds.clone(),
        sleep_seen: game.sleep_seen,
        lead_killers: game.lead_killers.clone(),
        lid_openers: game.lid_openers.clone(),
        entity_attachments: game.entity_attachments.clone(),
        player_attachments: game.player_state.attachments.clone(),
        guest_attachments: game.lan.as_ref().map(|host| {
            host.hub.guests.iter().map(|g| (g.uuid, (*g.attachments).clone())).collect()
        }).unwrap_or_default(),
        scheduled_events: game.fns.schedule.clone(),
        scoreboard: Arc::new(game.score.board.clone()),
        command_storage: Some(Arc::new(game.score.storage.clone())),
        stopwatches_elapsed: Some(snapshot_stopwatches_elapsed(&game.score.stopwatches)),
        sound_seed_state: None,
        det_rng_uniquifier: current_det_rng_uniquifier(),
        cmd_post_effects: game.cmds.post_effects.clone(),
        guests,
        offline_player_data: empty_offline_files_arc(),
        levels,
        mob_players: game.lan.as_ref().map(|h| h.mob_players.clone()).unwrap_or_default(),
        disk_restored: true,
        disk_unload_epoch: current_chunk_unload_epoch(),
        disk_mutation_epoch: current_world_disk_mutation_epoch(),
        client_using: game.using,
        client_use_duration: game.use_duration,
        client_use_ticks_set: false,
        client_crossbow_sounds: game.crossbow_sounds,
    })
}

pub fn create_slot_checkpoint_on_server(
    game: &mut Game<'_>,
    requester: Option<u128>,
    slot: &str,
) -> bool {
    create_slot_checkpoint_on_server_opts(game, requester, slot, true)
}

pub fn create_slot_checkpoint_on_server_opts(
    game: &mut Game<'_>,
    requester: Option<u128>,
    slot: &str,
    queue_disk: bool,
) -> bool {
    if !is_valid_slot_name(slot.trim()) {
        return false;
    }
    if queue_disk && !is_slot_storage_writable(&game.world_root, slot) {
        return false;
    }
    let t_capture_start = std::time::Instant::now();
    let now = game.world.game_time;
    bench_begin_fast(false, now);

    let t_cart = std::time::Instant::now();
    promote_world_block_entity_tickers(&mut game.world);
    for parked in game.levels.parked.values_mut() {
        promote_world_block_entity_tickers(&mut parked.world);
    }
    if !game.world.block_entities.is_empty() {
        let open_cart_keys: Vec<(i32, i32, i32)> = game
            .world
            .block_entities
            .keys()
            .copied()
            .filter(|k| k.1 == horizon_gameplay::minecarts::CART_KEY_Y)
            .collect();
        for key in open_cart_keys {
            game.store_cart_items(key);
        }
    }
    let cart_flush_ns = t_cart.elapsed().as_nanos().min(u64::MAX as u128) as u64;

    let t_players = std::time::Instant::now();
    let (guests, online) = capture_guests_snapshot(game);
    bench_add_players(online.len());
    bench_accum(Phase::CapturePlayers, t_players);

    let t_chunks = std::time::Instant::now();
    let mut cow_entity_lists_reused = 0usize;
    let mut be_ns = 0u64;
    let mut entities_ns = 0u64;

    let mut levels = HashMap::new();
    let (active_lvl, active_reused, active_ent_reused, active_be_ns, active_ent_ns) =
        capture_level_snapshot_cow(game, game.dim, false);
    let cow_chunks_reused = active_reused;
    cow_entity_lists_reused += active_ent_reused;
    be_ns += active_be_ns;
    entities_ns += active_ent_ns;
    let active_chunks_arc = Arc::clone(&active_lvl.chunks);
    levels.insert(game.dim, active_lvl);

    for (&dim, parked) in &game.levels.parked {
        let (plvl, _, p_ent_reused, p_be_ns, p_ent_ns) =
            capture_parked_snapshot_cow(game, dim, parked, false);
        cow_entity_lists_reused += p_ent_reused;
        be_ns += p_be_ns;
        entities_ns += p_ent_ns;
        levels.insert(dim, plvl);
    }
    let total_chunks: usize = levels.values().map(|l| l.chunks.len()).sum();
    let total_mobs: usize = levels.values().map(|l| l.mobs.len()).sum();
    bench_add_chunks(total_chunks);
    bench_add_mobs(total_mobs);
    bench_accum(Phase::CaptureChunks, t_chunks);

    let t_globals = std::time::Instant::now();
    let (anchor_set, policy) = with_state(|st| {
        let anchors: HashSet<u128> = resolve_anchors(&st.anchor, &online, now, requester)
            .into_iter()
            .collect();
        (anchors, st.policy)
    });

    let (slot_trader_dat, slot_trader_tag, slot_trader_dirty) = capture_trader_snapshot(game);
    let timeline = Arc::new(TimelineSnapshot {
        anchor_ids: anchor_set.clone(),
        policy,
        game_time: game.world.game_time,
        day_time: game.world.day_time,
        weather: game.world.weather,
        health_rules: game.world.health_rules,
        rules: Arc::new(game.ui.rules.clone()),
        border: game.border.clone(),
        bossbars: game.bosses.bars.pack(),
        sculk_tracker: game.sculk.tracker,
        sculk_darkness: game.sculk.darkness,
        dragon_fight_dat: None,
        fight_tag: Some(game.fight.rreturn_pack()),
        trader_dat: slot_trader_dat,
        trader_tag: slot_trader_tag,
        rand_sequences: Arc::new(game.rand_sequences.clone()),
        region_files: HashSet::new(),
        difficulty: game.ui.difficulty,
        difficulty_locked: game.level.difficulty_locked,
        clock_rate: game.clock.rate(),
        clock_frozen: game.clock.frozen(),
        time_rate: game.ui.clock.rate,
        time_partial: game.ui.clock.partial,
        time_paused: game.ui.clock.paused,
        command_clocks: game.ui.command_clocks.clone(),
        world_spawn: game.level.world_spawn,
        world_spawn_angle: game.level.world_spawn_angle,
        next_entity: game.next_entity,
        ticked_entities_through: game.ticked_entities_through,
        ordered_state: game.rreturn_capture_ordered_state(),
        cat_tick: game.creatures.cat.next_tick,
        phantom_tick: game.stats.rreturn_phantom_tick(),
        patrol_next_tick: game.rreturn_patrol_next_tick(),
        trader_tick_delay: current_trader_tick_delay(),
        trader_dirty: slot_trader_dirty,
        village_siege: current_village_siege(),
        player_extra: game.level.player_extra.clone(),
        shoulder_time: game.creatures.shoulder_time.clone(),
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
        end_gateway_cooldowns: game.end.rreturn_gateway_cooldowns(),
        lectern_pulses: game.lectern_pulses.clone(),
        player_beds: game.player_beds.clone(),
        sleep_seen: game.sleep_seen,
        lead_killers: game.lead_killers.clone(),
        lid_openers: game.lid_openers.clone(),
        entity_attachments: game.entity_attachments.clone(),
        player_attachments: game.player_state.attachments.clone(),
        guest_attachments: game
            .lan
            .as_ref()
            .map(|host| {
                host.hub
                    .guests
                    .iter()
                    .map(|g| (g.uuid, (*g.attachments).clone()))
                    .collect()
            })
            .unwrap_or_default(),
        scheduled_events: game.fns.schedule.clone(),
        scoreboard: Arc::new(game.score.board.clone()),
        command_storage: Some(Arc::new(game.score.storage.clone())),
        stopwatches_elapsed: Some(snapshot_stopwatches_elapsed(&game.score.stopwatches)),
        sound_seed_state: None,
        det_rng_uniquifier: current_det_rng_uniquifier(),
        cmd_post_effects: game.cmds.post_effects.clone(),
        guests,
        offline_player_data: empty_offline_files_arc(),
        levels,
        mob_players: game
            .lan
            .as_ref()
            .map(|h| h.mob_players.clone())
            .unwrap_or_default(),
        disk_restored: true,
        disk_unload_epoch: current_chunk_unload_epoch(),
        disk_mutation_epoch: current_world_disk_mutation_epoch(),
        client_using: game.using,
        client_use_duration: game.use_duration,
        client_use_ticks_set: false,
        client_crossbow_sounds: game.crossbow_sounds,
    });
    bench_accum(Phase::CaptureGlobals, t_globals);

    let t_world_state = std::time::Instant::now();
    with_state_mut(|st| {
        st.anchor_ids = anchor_set;
        st.has_checkpoint = true;
        st.last_save_tick = now;
        st.current_intensity = 0.0;
        st.peak_intensity = 0.0;
        st.relax_ticks = 0;
    });

    set_slot_snapshot(slot, Arc::clone(&timeline));

    let t_cli = std::time::Instant::now();
    let client_snap = Arc::new(ClientBlockSnapshot {
        dim: game.dim,
        chunks: active_chunks_arc,
        changed_hint: None,
        removed_hint: None,
    });
    set_client_slot_snapshot(slot, client_snap);
    let client_snap_ns = t_cli.elapsed().as_nanos().min(u64::MAX as u128) as u64;

    if let Ok(mut tr) = loop_tracker().write() {
        tr.on_checkpoint(game.world.game_time);
    }
    record_scrub_checkpoint_marker(game.world.game_time);

    let t_queue = std::time::Instant::now();
    if queue_disk {
        enqueue_pending_disk_persist(&game.world_root, slot, timeline);
    }
    let queue_persist_ns = t_queue.elapsed().as_nanos().min(u64::MAX as u128) as u64;
    bench_add_ns(Phase::QueueDiskPersist, queue_persist_ns);
    bench_accum(Phase::CaptureWorldState, t_world_state);

    let total_ns = t_capture_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
    let _ = bench_close_silent();
    let bg_last_ns = bg_disk_persist_last_ns();

    let save_bench = SaveBenchmark {
        total_ms: total_ns as f64 / 1_000_000.0,
        flush_ms: cart_flush_ns as f64 / 1_000_000.0,
        disk_write_ms: queue_persist_ns as f64 / 1_000_000.0,
        chunks: total_chunks,
        mobs: total_mobs,
        total_ns,
        cart_flush_ns,
        players_ns: bench_phase_ns(Phase::CapturePlayers),
        chunks_ns: bench_phase_ns(Phase::CaptureChunks),
        be_ns,
        entities_ns,
        globals_ns: bench_phase_ns(Phase::CaptureGlobals),
        client_snap_ns,
        queue_persist_ns,
        client_ui_ns: 0,
        bg_disk_last_ns: bg_last_ns,
        cow_chunks_reused,
        cow_entity_lists_reused,
    };
    with_state_mut(|st| st.last_save_benchmark = Some(save_bench));
    enqueue_save_bench_log(&game.world_root, slot, save_bench, queue_disk);
    true
}
