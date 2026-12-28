use super::super::{Dim, Game};
use super::capture::capture_guests_snapshot;
use super::scrub_perf::*;
use super::scrub_server_types::*;
use super::snapshots::*;
use super::types::*;
use horizon_client::{
    chunk::Chunk,
    command_storage::CommandStorage,
    containers::BlockEntity,
    fast_hash::FxHashMap,
    gamerules::GameRules,
    items::ItemStack,
    raid::Raids,
    save::block_entity_encode,
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    world::{HealthRules, Weather},
    worldborder::WorldBorder,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::{BlockPos, ChunkPos},
    random::LevelRandom,
    ticks::ChunkTicks,
};
use horizon_mod_runtime::attachments::Attachments;
use horizon_world::level::{BlockEventData, MovingPiston, Ticks};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, OnceLock},
};


use super::scrub_server_cow::*;
use super::scrub_server_cow_diffs::*;
use super::scrub_server_entity_cow::*;

pub fn capture_cow_level_direct(
    game: &Game<'_>,
    dim: Dim,
    world: &horizon_client::world::World,
    prev: &mut CowLevelPrev,
    any_menu_open: bool,
    force_full: bool,
    dropped_full: bool,
) -> CowLevelRecord {
    let m_chunks_0 = StatmMem::current();
    let live_chunks = &*world.chunks;
    let chunk_changes = diff_chunks_via_touch(world, prev, force_full);
    let m_chunks_1 = StatmMem::current();
    record_mem_cow_chunks(
        game.world.game_time,
        m_chunks_0,
        m_chunks_1,
        live_chunks.len(),
        chunk_changes.len(),
    );

    let player_chunks = collect_dim_player_chunks(game, dim);

    let m_be_0 = StatmMem::current();
    let (be_changes, beehive_ticking) = diff_block_entities_native_cow(
        game,
        world,
        &game.hoppers,
        &game.lid_openers,
        &chunk_changes,
        &player_chunks,
        any_menu_open,
        true,
        prev,
        force_full,
    );
    let m_be_1 = StatmMem::current();
    record_mem_cow_be(
        game.world.game_time,
        m_be_0,
        m_be_1,
        be_changes.len(),
        !be_changes.is_empty(),
    );
    let (be_ticker_order, be_asleep) = diff_be_tick_meta_cow(world, prev, force_full);

    let block_names = if world.block_names.is_empty() {
        prev.block_names = None;
        empty_block_names()
    } else if prev.world_revision == world.revision
        && let Some(p) = &prev.block_names
        && p.len() == world.block_names.len()
    {
        Arc::clone(p)
    } else if let Some(p) = &prev.block_names
        && **p == world.block_names
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(world.block_names.clone());
        prev.block_names = Some(Arc::clone(&arc));
        arc
    };

    let be_attachments = if chunk_changes.is_empty()
        && be_changes.is_empty()
        && let Some(p) = &prev.be_attachments
    {
        Arc::clone(p)
    } else {
        let mut atts = Vec::new();
        for &(cx, cz) in live_chunks.keys() {
            atts.extend(world.block_entities.chunk_attachments(cx, cz));
        }
        if atts.is_empty() {
            let empty = empty_be_attachments();
            prev.be_attachments = Some(Arc::clone(&empty));
            empty
        } else if let Some(p) = &prev.be_attachments
            && p.len() == atts.len()
            && p.iter()
                .zip(atts.iter())
                .all(|((pa, aa), (pb, ab))| pa == pb && aa.to_nbt() == ab.to_nbt())
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(atts);
            prev.be_attachments = Some(Arc::clone(&arc));
            arc
        }
    };

    let world_attachments = if prev.world_revision == world.revision
        && let Some(p) = &prev.world_attachments
    {
        Arc::clone(p)
    } else {
        let cur_nbt = world.attachments.to_nbt();
        if cur_nbt.is_empty() {
            let empty = empty_world_attachments();
            prev.world_attachments = Some(Arc::clone(&empty));
            empty
        } else if let Some(p) = &prev.world_attachments
            && p.to_nbt() == cur_nbt
        {
            Arc::clone(p)
        } else {
            let arc = Arc::new(world.attachments.clone());
            prev.world_attachments = Some(Arc::clone(&arc));
            arc
        }
    };
    prev.world_revision = world.revision;

    let b_tag = game.border.pack();
    let border = if prev.border_tag.as_ref() == Some(&b_tag)
        && let Some(p) = &prev.border
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.border.clone());
        prev.border_tag = Some(b_tag);
        prev.border = Some(Arc::clone(&arc));
        arc
    };

    let (inhabited_changes, inhabited_ticking) =
        diff_inhabited_cow(&world.inhabited, prev, force_full);

    let forced_chunks = if let Some(p) = &prev.forced_chunks
        && **p == game.streaming.forced
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.streaming.forced.clone());
        prev.forced_chunks = Some(Arc::clone(&arc));
        arc
    };

    macro_rules! cow_stamped_or_empty {
        ($field:ident, $stamp_field:ident, $live:expr, $empty_fn:expr) => {{
            if $live.is_empty() {
                prev.$stamp_field = Some($live.stamp());
                prev.$field = None;
                $empty_fn()
            } else {
                let st = $live.stamp();
                if prev.$stamp_field == Some(st) && prev.$field.is_some() {
                    Arc::clone(prev.$field.as_ref().unwrap())
                } else {
                    let arc = Arc::new($live.clone());
                    prev.$stamp_field = Some(st);
                    prev.$field = Some(Arc::clone(&arc));
                    arc
                }
            }
        }};
    }

    let m_mobs_0 = StatmMem::current();
    let (mob_changes, mob_order_changed) =
        diff_mobs_cow(&game.mobs, &mut prev.mobs, &mut prev.mob_order, force_full);
    let m_mobs_1 = StatmMem::current();
    record_mem_cow_mobs(game.world.game_time, m_mobs_0, m_mobs_1, mob_changes.len());

    let (dropped_changes, dropped_order_changed, dropped_is_full) =
        cow_capture_dropped_sparse(&game.dropped, game.world.game_time, prev, dropped_full);
    let (orbs, orbs_age_delta) = cow_capture_orbs(&game.orbs, prev);
    let tnts = cow_stamped_or_empty!(tnts, tnts_stamp, game.tnts, empty_tnts);
    let paintings = cow_capture_paintings(&game.paintings, prev);
    let item_frames = cow_capture_item_frames(&game.item_frames, prev);
    let armor_stands =
        cow_stamped_or_empty!(armor_stands, stands_stamp, game.armor_stands, empty_armor_stands);
    let (cushions, cushions_check_delta) = cow_capture_cushions(&game.cushions, prev);
    let crystals = cow_stamped_or_empty!(crystals, crystals_stamp, game.crystals, empty_crystals);

    let projectiles = cow_stamped_or_empty!(
        projectiles,
        proj_stamp,
        game.creatures.projectiles,
        empty_proj
    );
    let boats = cow_stamped_or_empty!(boats, boats_stamp, game.boats, empty_boats);
    let (carts_changes, carts_order_changed, carts_is_full) =
        cow_capture_carts_sparse(&game.carts, game.world.game_time, prev, dropped_full);
    let falling = cow_stamped_or_empty!(falling, falling_stamp, game.falling, empty_falling);

    let others = if game.others.is_empty() {
        empty_others()
    } else {
        Arc::new(game.others.clone())
    };
    let fangs = if game.fangs.list.is_empty() {
        empty_fangs()
    } else {
        Arc::new(game.fangs.list.clone())
    };

    let tridents = if game.tridents.is_empty() {
        empty_tridents()
    } else {
        let registry = game.pack.assets.registry;
        Arc::new(
            game.tridents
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
                .collect(),
        )
    };

    let rockets = if game.rockets.is_empty() {
        empty_rockets()
    } else {
        Arc::new(
            game.rockets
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
                .collect(),
        )
    };

    let breath_clouds = if game.breath_clouds.is_empty() {
        empty_breath()
    } else {
        Arc::new(
            game.breath_clouds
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
                .collect(),
        )
    };

    let thrown_potions = if game.potions.thrown.is_empty() {
        empty_thrown_potions()
    } else {
        Arc::new(game.potions.rreturn_capture_thrown())
    };

    let ominous_spawners = if game.ominous_spawners.is_empty() {
        empty_ominous()
    } else {
        Arc::new(
            game.ominous_spawners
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
        )
    };

    let m_ticks_0 = StatmMem::current();
    let chunk_tick_changes = diff_chunk_ticks_cow(live_chunks, &game.block_ticks, prev, force_full);
    let m_ticks_1 = StatmMem::current();
    record_mem_cow_ticks(
        game.world.game_time,
        m_ticks_0,
        m_ticks_1,
        chunk_tick_changes.len(),
    );

    let block_events = if game.block_ticks.block_events.is_empty() {
        prev.block_events = None;
        empty_block_events()
    } else if let Some(p) = &prev.block_events
        && **p == game.block_ticks.block_events
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.block_ticks.block_events.clone());
        prev.block_events = Some(Arc::clone(&arc));
        arc
    };
    let moving_pistons = if game.block_ticks.moving_pistons.is_empty() {
        prev.moving_pistons = None;
        empty_moving_pistons()
    } else if let Some(p) = &prev.moving_pistons
        && **p == game.block_ticks.moving_pistons
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.block_ticks.moving_pistons.clone());
        prev.moving_pistons = Some(Arc::clone(&arc));
        arc
    };
    let piston_pushes = if game.block_ticks.piston_pushes.is_empty() {
        prev.piston_pushes = None;
        empty_piston_pushes()
    } else if let Some(p) = &prev.piston_pushes
        && **p == game.block_ticks.piston_pushes
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.block_ticks.piston_pushes.clone());
        prev.piston_pushes = Some(Arc::clone(&arc));
        arc
    };
    let torch_toggles = if game.block_ticks.torch_toggles.is_empty() {
        prev.torch_toggles = None;
        empty_torch_toggles()
    } else if let Some(p) = &prev.torch_toggles
        && **p == game.block_ticks.torch_toggles
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.block_ticks.torch_toggles.clone());
        prev.torch_toggles = Some(Arc::clone(&arc));
        arc
    };
    let comparator_outputs = if game.block_ticks.comparator_outputs.is_empty() {
        prev.comparator_outputs = None;
        empty_comparators()
    } else if let Some(p) = &prev.comparator_outputs
        && **p == game.block_ticks.comparator_outputs
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.block_ticks.comparator_outputs.clone());
        prev.comparator_outputs = Some(Arc::clone(&arc));
        arc
    };
    let hoppers = if game.hoppers.is_empty() {
        prev.hoppers = None;
        empty_hoppers()
    } else if let Some(p) = &prev.hoppers
        && p.len() == game.hoppers.len()
        && p.iter()
            .all(|(k, v)| game.hoppers.get(k).is_some_and(|lv| v.cooldown == lv.cooldown))
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.hoppers.clone());
        prev.hoppers = Some(Arc::clone(&arc));
        arc
    };

    let knot_ids = if let Some(p) = &prev.knot_ids
        && **p == game.knot_ids
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.knot_ids.clone());
        prev.knot_ids = Some(Arc::clone(&arc));
        arc
    };

    let m_raw_0 = StatmMem::current();
    let persist_uuid_changes = diff_persist_uuids_cow(&game.persist.uuids, prev, force_full);
    let persist_raw_changes = diff_persist_raw_cow(&game.persist.raw, prev, force_full);
    let m_raw_1 = StatmMem::current();
    record_mem_cow_persist(
        game.world.game_time,
        m_raw_0,
        m_raw_1,
        persist_raw_changes.len(),
    );

    let raids_mem = if game.raiding.raids.map.is_empty() {
        prev.raids_mem = None;
        Some(empty_raids())
    } else {
        let arc = Arc::new(game.raiding.raids.clone());
        prev.raids_mem = Some(Arc::clone(&arc));
        Some(arc)
    };
    let cur_raid_runtime = capture_raiding_runtime(&game.raiding, dim);
    let raid_runtime = if let Some(prev_rt) = prev.raid_runtime.as_ref()
        && **prev_rt == cur_raid_runtime
    {
        Arc::clone(prev_rt)
    } else {
        let arc = Arc::new(cur_raid_runtime);
        prev.raid_runtime = Some(Arc::clone(&arc));
        arc
    };

    let chest_openers = if world.chest_openers.is_empty() {
        prev.chest_openers = None;
        empty_chest_openers()
    } else if let Some(p) = &prev.chest_openers
        && p.len() == world.chest_openers.len()
        && p.iter().all(|(k, v)| world.chest_openers.get(k) == Some(v))
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(world.chest_openers.iter().map(|(&k, &v)| (k, v)).collect());
        prev.chest_openers = Some(Arc::clone(&arc));
        arc
    };
    let shulker_anims = if game.be_anims.shulkers.is_empty() {
        prev.shulker_anims = None;
        empty_shulker_anims()
    } else if let Some(p) = &prev.shulker_anims
        && p.len() == game.be_anims.shulkers.len()
        && p.iter().all(|(k, v)| game.be_anims.shulkers.get(k) == Some(v))
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(
            game.be_anims
                .shulkers
                .iter()
                .map(|(&k, v)| (k, v.clone()))
                .collect(),
        );
        prev.shulker_anims = Some(Arc::clone(&arc));
        arc
    };
    let gateway_anims = if game.be_anims.gateway_servers.is_empty() {
        prev.gateway_anims = None;
        empty_gateway_anims()
    } else if let Some(p) = &prev.gateway_anims
        && p.len() == game.be_anims.gateway_servers.len()
        && p.iter()
            .all(|(k, v)| game.be_anims.gateway_servers.get(k) == Some(v))
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(
            game.be_anims
                .gateway_servers
                .iter()
                .map(|(&k, &v)| (k, v))
                .collect(),
        );
        prev.gateway_anims = Some(Arc::clone(&arc));
        arc
    };
    let portals_entities = if game.portals.entities.is_empty() {
        prev.portals_entities = None;
        empty_portals_entities()
    } else if let Some(p) = &prev.portals_entities
        && p.len() == game.portals.entities.len()
        && p.iter().all(|(k, v)| {
            game.portals
                .entities
                .get(k)
                .is_some_and(|lv| portal_to_disk(*v) == portal_to_disk(*lv))
        })
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.portals.entities.clone());
        prev.portals_entities = Some(Arc::clone(&arc));
        arc
    };
    let lectern_pulses = if game.lectern_pulses.is_empty() {
        prev.lectern_pulses = None;
        empty_lectern_pulses()
    } else if let Some(p) = &prev.lectern_pulses
        && **p == game.lectern_pulses
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.lectern_pulses.clone());
        prev.lectern_pulses = Some(Arc::clone(&arc));
        arc
    };
    let lid_openers = if game.lid_openers.is_empty() {
        prev.lid_openers = None;
        empty_lid_openers()
    } else if let Some(p) = &prev.lid_openers
        && **p == game.lid_openers
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.lid_openers.clone());
        prev.lid_openers = Some(Arc::clone(&arc));
        arc
    };
    let persist_passenger_slots = if game.persist.passenger_slots.is_empty() {
        prev.persist_passenger_slots = None;
        empty_passenger_slots()
    } else {
        let arc = Arc::new(game.persist.passenger_slots.clone());
        prev.persist_passenger_slots = Some(Arc::clone(&arc));
        arc
    };
    let last_hurt_by_player = if game.last_hurt_by_player.is_empty() {
        prev.last_hurt_by_player = None;
        empty_hurt_by_player()
    } else if let Some(p) = &prev.last_hurt_by_player
        && **p == game.last_hurt_by_player
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.last_hurt_by_player.clone());
        prev.last_hurt_by_player = Some(Arc::clone(&arc));
        arc
    };
    let love_cause = if game.love_cause.is_empty() {
        prev.love_cause = None;
        empty_love_cause()
    } else if let Some(p) = &prev.love_cause
        && **p == game.love_cause
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.love_cause.clone());
        prev.love_cause = Some(Arc::clone(&arc));
        arc
    };
    let died = if game.died.is_empty() {
        prev.died = None;
        empty_died()
    } else if let Some(p) = &prev.died
        && p.len() == game.died.len()
        && p.iter().all(|id| game.died.contains(id))
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(game.died.iter().copied().collect());
        prev.died = Some(Arc::clone(&arc));
        arc
    };

    let rare_cand = CowLevelRare {
        be_ticker_order,
        be_asleep,
        block_names,
        be_attachments,
        world_attachments,
        chest_openers,
        border,
        shulker_anims,
        gateway_anims,
        fangs,
        ominous_spawners,
        portals_entities,
        lectern_pulses,
        lid_openers,
        inhabited_ticking,
        beehive_ticking,
        forced_chunks,
        comparator_outputs,
        torch_toggles,
        moving_pistons,
        piston_pushes,
        block_events,
        hoppers,
        orbs,
        projectiles,
        boats,
        tnts,
        falling,
        paintings,
        item_frames,
        armor_stands,
        cushions,
        others,
        crystals,
        dragon: game
            .dragon
            .as_ref()
            .map(DragonSnapshot::from_live)
            .map(Arc::new),
        tridents,
        rockets,
        breath_clouds,
        thrown_potions,
        knot_ids,
        persist_passenger_slots,
        raids_mem,
        raid_runtime,
        last_hurt_by_player,
        love_cause,
        died,
        spawn_tracker_history: capture_spawn_tracker_history(game.dim),
        sculk_runtime: match game.rreturn_capture_sculk_runtime() {
            None => None,
            Some(cur) => {
                if let Some(prev_arc) = prev.rare.as_ref().and_then(|r| r.sculk_runtime.as_ref())
                    && **prev_arc == cur
                {
                    Some(Arc::clone(prev_arc))
                } else {
                    Some(Arc::new(cur))
                }
            }
        },
    };
    let rare = if let Some(prev_r) = &prev.rare
        && cow_level_rare_ptr_eq(prev_r, &rare_cand)
    {
        Arc::clone(prev_r)
    } else {
        let arc = Arc::new(rare_cand);
        prev.rare = Some(Arc::clone(&arc));
        arc
    };

    CowLevelRecord {
        end_clock: world.end_clock,
        random: world.random.clone(),
        random_tick_value: game.block_ticks.random_tick_value,
        orbs_age_delta,
        cushions_check_delta,
        dropped_is_full,
        carts_is_full,
        light_edits: world.light_edits.clone(),
        dirty_light: world.dirty_light.iter().copied().collect(),
        seam_light: world.seam_light.iter().copied().collect(),
        rare,
        deltas: CowLevelDeltas::from_vecs(
            chunk_changes,
            be_changes,
            inhabited_changes,
            chunk_tick_changes,
            mob_changes,
            mob_order_changed,
            dropped_changes,
            dropped_order_changed,
            carts_changes,
            carts_order_changed,
            persist_uuid_changes,
            persist_raw_changes,
        ),
    }
}


pub fn snapshot_level_headers(
    prev: &mut CowLevelPrev,
) -> (
    Arc<FxHashMap<(i32, i32), Arc<Chunk>>>,
    Arc<HashMap<(i32, i32), Arc<(ChunkTicks, ChunkTicks)>>>,
    Arc<HashMap<(i32, i32, i32), Arc<BlockEntity>>>,
    Vec<Arc<super::super::Mob>>,
    Arc<HashMap<u32, Arc<Tag>>>,
    Arc<HashMap<u32, [i32; 4]>>,
    Arc<FxHashMap<(i32, i32), i64>>,
) {
    let h_chunks = if !prev.chunks_dirty_since_hdr
        && let Some(a) = &prev.chunks_hdr_arc
    {
        Arc::clone(a)
    } else {
        let a = Arc::new(prev.chunks.clone());
        prev.chunks_hdr_arc = Some(Arc::clone(&a));
        prev.chunks_dirty_since_hdr = false;
        a
    };
    let h_ticks = if !prev.ticks_dirty_since_hdr
        && let Some(a) = &prev.ticks_hdr_arc
    {
        Arc::clone(a)
    } else {
        let a = Arc::new(prev.chunk_ticks.clone());
        prev.ticks_hdr_arc = Some(Arc::clone(&a));
        prev.ticks_dirty_since_hdr = false;
        a
    };
    if !prev.beehive_ticks_delta.is_empty() {
        for (pos, delta) in prev.beehive_ticks_delta.drain() {
            if delta != 0
                && let Some(be_arc) = prev.block_entities.get_mut(&pos)
                && let BlockEntity::Beehive(hive) = Arc::make_mut(be_arc)
            {
                for b in &mut hive.bees {
                    b.ticks_in_hive = b.ticks_in_hive.wrapping_add(delta);
                }
            }
        }
        prev.be_dirty_since_hdr = true;
    }
    let h_be = if !prev.be_dirty_since_hdr
        && let Some(a) = &prev.be_hdr_arc
    {
        Arc::clone(a)
    } else {
        let a = Arc::new(prev.block_entities.clone());
        prev.be_hdr_arc = Some(Arc::clone(&a));
        prev.be_dirty_since_hdr = false;
        a
    };
    let h_mobs: Vec<Arc<super::super::Mob>> = prev
        .mob_order
        .iter()
        .filter_map(|id| prev.mobs.get(id).map(Arc::clone))
        .collect();
    let h_raw = if !prev.persist_raw_dirty
        && let Some(a) = &prev.persist_raw_hdr_arc
    {
        Arc::clone(a)
    } else {
        let a = Arc::new(prev.persist_raw.clone());
        prev.persist_raw_hdr_arc = Some(Arc::clone(&a));
        prev.persist_raw_dirty = false;
        a
    };
    let h_uuids = if !prev.persist_uuids_dirty
        && let Some(a) = &prev.persist_uuids_hdr_arc
    {
        Arc::clone(a)
    } else {
        let a = Arc::new(prev.persist_uuids.clone());
        prev.persist_uuids_hdr_arc = Some(Arc::clone(&a));
        prev.persist_uuids_dirty = false;
        a
    };
    let h_inh = if !prev.inhabited_dirty_since_hdr
        && let Some(a) = &prev.inhabited_hdr_arc
    {
        Arc::clone(a)
    } else {
        let a = Arc::new(prev.inhabited.clone());
        prev.inhabited_hdr_arc = Some(Arc::clone(&a));
        prev.inhabited_dirty_since_hdr = false;
        a
    };
    (h_chunks, h_ticks, h_be, h_mobs, h_raw, h_uuids, h_inh)
}
