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

use super::capture::*;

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
    let raid_runtime = capture_raiding_runtime(&p.raiding, dim);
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
        light_edits: p.world.light_edits.clone(),
        dirty_light: p.world.dirty_light.clone(),
        seam_light: p.world.seam_light.clone(),
        spawn_tracker_history: capture_spawn_tracker_history(dim),
        sculk_runtime: None,
    };
    (snap, chunks_reused, ent_reused, be_ns, entities_ns)
}

