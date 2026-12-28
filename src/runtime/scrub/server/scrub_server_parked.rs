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

pub fn capture_cow_parked_direct(
    game: &Game<'_>,
    dim: Dim,
    parked: &crate::game::levels::Parked,
    prev: &mut CowLevelPrev,
    force_full: bool,
    dropped_full: bool,
) -> CowLevelRecord {
    let world = &parked.world;
    let live_chunks = &*world.chunks;
    let chunk_changes = diff_chunks_via_touch(world, prev, force_full);

    let player_chunks = collect_dim_player_chunks(game, dim);
    let (be_changes, beehive_ticking) = diff_block_entities_native_cow(
        game,
        world,
        &parked.hoppers,
        &parked.lid_openers,
        &chunk_changes,
        &player_chunks,
        false,
        false,
        prev,
        force_full,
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

    let b_tag = parked.border.pack();
    let border = if prev.border_tag.as_ref() == Some(&b_tag)
        && let Some(p) = &prev.border
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.border.clone());
        prev.border_tag = Some(b_tag);
        prev.border = Some(Arc::clone(&arc));
        arc
    };

    let (inhabited_changes, inhabited_ticking) =
        diff_inhabited_cow(&world.inhabited, prev, force_full);

    let forced_chunks = if let Some(p) = &prev.forced_chunks
        && **p == parked.streaming.forced
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.streaming.forced.clone());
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

    let (mob_changes, mob_order_changed) =
        diff_mobs_cow(&parked.mobs, &mut prev.mobs, &mut prev.mob_order, force_full);
    let (dropped_changes, dropped_order_changed, dropped_is_full) =
        cow_capture_dropped_sparse(&parked.dropped, game.world.game_time, prev, dropped_full);
    let (orbs, orbs_age_delta) = cow_capture_orbs(&parked.orbs, prev);
    let tnts = cow_stamped_or_empty!(tnts, tnts_stamp, parked.tnts, empty_tnts);
    let paintings = cow_capture_paintings(&parked.paintings, prev);
    let item_frames = cow_capture_item_frames(&parked.item_frames, prev);
    let armor_stands =
        cow_stamped_or_empty!(armor_stands, stands_stamp, parked.armor_stands, empty_armor_stands);
    let (cushions, cushions_check_delta) = cow_capture_cushions(&parked.cushions, prev);
    let crystals = cow_stamped_or_empty!(crystals, crystals_stamp, parked.crystals, empty_crystals);

    let projectiles = cow_stamped_or_empty!(
        projectiles,
        proj_stamp,
        parked.projectiles,
        empty_proj
    );
    let boats = cow_stamped_or_empty!(boats, boats_stamp, parked.boats, empty_boats);
    let (carts_changes, carts_order_changed, carts_is_full) =
        cow_capture_carts_sparse(&parked.carts, game.world.game_time, prev, dropped_full);
    let falling = cow_stamped_or_empty!(falling, falling_stamp, parked.falling, empty_falling);

    let others = if parked.others.is_empty() {
        empty_others()
    } else {
        Arc::new(parked.others.clone())
    };
    let fangs = if parked.fangs.list.is_empty() {
        empty_fangs()
    } else {
        Arc::new(parked.fangs.list.clone())
    };

    let tridents = if parked.tridents.is_empty() {
        empty_tridents()
    } else {
        let registry = game.pack.assets.registry;
        Arc::new(
            parked
                .tridents
                .iter()
                .map(|t| {
                    let uuid = parked.persist.uuids.get(&t.id).copied().unwrap_or([0; 4]);
                    let raw = parked.persist.raw.get(&t.id);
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
    let rockets = if parked.rockets.is_empty() {
        empty_rockets()
    } else {
        Arc::new(
            parked
                .rockets
                .iter()
                .map(|r| {
                    let uuid = parked.persist.uuids.get(&r.id).copied().unwrap_or([0; 4]);
                    let raw = parked.persist.raw.get(&r.id);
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
    let breath_clouds = if parked.breath_clouds.is_empty() {
        empty_breath()
    } else {
        Arc::new(
            parked
                .breath_clouds
                .iter()
                .map(|c| {
                    let uuid = parked.persist.uuids.get(&c.id).copied().unwrap_or([0; 4]);
                    let raw = parked.persist.raw.get(&c.id);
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
    let thrown_potions = empty_thrown_potions();
    let ominous_spawners = if parked.ominous_spawners.is_empty() {
        empty_ominous()
    } else {
        Arc::new(
            parked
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
        )
    };

    let chunk_tick_changes = diff_chunk_ticks_cow(live_chunks, &parked.block_ticks, prev, force_full);

    let block_events = if parked.block_ticks.block_events.is_empty() {
        prev.block_events = None;
        empty_block_events()
    } else if let Some(p) = &prev.block_events && **p == parked.block_ticks.block_events {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.block_ticks.block_events.clone());
        prev.block_events = Some(Arc::clone(&arc));
        arc
    };
    let moving_pistons = if parked.block_ticks.moving_pistons.is_empty() {
        prev.moving_pistons = None;
        empty_moving_pistons()
    } else if let Some(p) = &prev.moving_pistons && **p == parked.block_ticks.moving_pistons {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.block_ticks.moving_pistons.clone());
        prev.moving_pistons = Some(Arc::clone(&arc));
        arc
    };
    let piston_pushes = if parked.block_ticks.piston_pushes.is_empty() {
        prev.piston_pushes = None;
        empty_piston_pushes()
    } else if let Some(p) = &prev.piston_pushes && **p == parked.block_ticks.piston_pushes {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.block_ticks.piston_pushes.clone());
        prev.piston_pushes = Some(Arc::clone(&arc));
        arc
    };
    let torch_toggles = if parked.block_ticks.torch_toggles.is_empty() {
        prev.torch_toggles = None;
        empty_torch_toggles()
    } else if let Some(p) = &prev.torch_toggles && **p == parked.block_ticks.torch_toggles {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.block_ticks.torch_toggles.clone());
        prev.torch_toggles = Some(Arc::clone(&arc));
        arc
    };
    let comparator_outputs = if parked.block_ticks.comparator_outputs.is_empty() {
        prev.comparator_outputs = None;
        empty_comparators()
    } else if let Some(p) = &prev.comparator_outputs && **p == parked.block_ticks.comparator_outputs {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.block_ticks.comparator_outputs.clone());
        prev.comparator_outputs = Some(Arc::clone(&arc));
        arc
    };
    let hoppers = if parked.hoppers.is_empty() {
        prev.hoppers = None;
        empty_hoppers()
    } else if let Some(p) = &prev.hoppers
        && p.len() == parked.hoppers.len()
        && p.iter()
            .all(|(k, v)| parked.hoppers.get(k).is_some_and(|lv| v.cooldown == lv.cooldown))
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.hoppers.clone());
        prev.hoppers = Some(Arc::clone(&arc));
        arc
    };

    let knot_ids = if let Some(p) = &prev.knot_ids
        && **p == parked.knot_ids
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.knot_ids.clone());
        prev.knot_ids = Some(Arc::clone(&arc));
        arc
    };

    let persist_uuid_changes = diff_persist_uuids_cow(&parked.persist.uuids, prev, force_full);
    let persist_raw_changes = diff_persist_raw_cow(&parked.persist.raw, prev, force_full);

    let raids_mem = if parked.raiding.raids.map.is_empty() {
        prev.raids_mem = None;
        Some(empty_raids())
    } else {
        let arc = Arc::new(parked.raiding.raids.clone());
        prev.raids_mem = Some(Arc::clone(&arc));
        Some(arc)
    };
    let cur_raid_runtime = capture_raiding_runtime(&parked.raiding, dim);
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
    let shulker_anims = if parked.anims.shulkers.is_empty() {
        prev.shulker_anims = None;
        empty_shulker_anims()
    } else if let Some(p) = &prev.shulker_anims
        && p.len() == parked.anims.shulkers.len()
        && p.iter().all(|(k, v)| parked.anims.shulkers.get(k) == Some(v))
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(
            parked
                .anims
                .shulkers
                .iter()
                .map(|(&k, v)| (k, v.clone()))
                .collect(),
        );
        prev.shulker_anims = Some(Arc::clone(&arc));
        arc
    };
    let gateway_anims = if parked.anims.gateway_servers.is_empty() {
        prev.gateway_anims = None;
        empty_gateway_anims()
    } else if let Some(p) = &prev.gateway_anims
        && p.len() == parked.anims.gateway_servers.len()
        && p.iter()
            .all(|(k, v)| parked.anims.gateway_servers.get(k) == Some(v))
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(
            parked
                .anims
                .gateway_servers
                .iter()
                .map(|(&k, &v)| (k, v))
                .collect(),
        );
        prev.gateway_anims = Some(Arc::clone(&arc));
        arc
    };
    let portals_entities = if parked.portal_states.is_empty() {
        prev.portals_entities = None;
        empty_portals_entities()
    } else if let Some(p) = &prev.portals_entities
        && p.len() == parked.portal_states.len()
        && p.iter().all(|(k, v)| {
            parked
                .portal_states
                .get(k)
                .is_some_and(|lv| portal_to_disk(*v) == portal_to_disk(*lv))
        })
    {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.portal_states.clone());
        prev.portals_entities = Some(Arc::clone(&arc));
        arc
    };
    let lectern_pulses = if parked.lectern_pulses.is_empty() {
        prev.lectern_pulses = None;
        empty_lectern_pulses()
    } else if let Some(p) = &prev.lectern_pulses && **p == parked.lectern_pulses {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.lectern_pulses.clone());
        prev.lectern_pulses = Some(Arc::clone(&arc));
        arc
    };
    let lid_openers = if parked.lid_openers.is_empty() {
        prev.lid_openers = None;
        empty_lid_openers()
    } else if let Some(p) = &prev.lid_openers && **p == parked.lid_openers {
        Arc::clone(p)
    } else {
        let arc = Arc::new(parked.lid_openers.clone());
        prev.lid_openers = Some(Arc::clone(&arc));
        arc
    };
    let persist_passenger_slots = if parked.persist.passenger_slots.is_empty() {
        prev.persist_passenger_slots = None;
        empty_passenger_slots()
    } else {
        let arc = Arc::new(parked.persist.passenger_slots.clone());
        prev.persist_passenger_slots = Some(Arc::clone(&arc));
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
        dragon: parked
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
        last_hurt_by_player: empty_hurt_by_player(),
        love_cause: empty_love_cause(),
        died: empty_died(),
        spawn_tracker_history: capture_spawn_tracker_history(dim),
        sculk_runtime: None,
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
        random_tick_value: parked.block_ticks.random_tick_value,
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

