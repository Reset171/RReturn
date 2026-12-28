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


pub fn mob_unchanged(live: &super::super::Mob, prev: &super::super::Mob) -> bool {
    live.id == prev.id
        && live.removed == prev.removed
        && live.age == prev.age
        && live.position == prev.position
        && live.previous == prev.previous
        && live.velocity == prev.velocity
        && live.yaw.to_bits() == prev.yaw.to_bits()
        && live.body_yaw.to_bits() == prev.body_yaw.to_bits()
        && live.head_yaw.to_bits() == prev.head_yaw.to_bits()
        && live.head_pitch.to_bits() == prev.head_pitch.to_bits()
        && live.health.to_bits() == prev.health.to_bits()
        && live.hurt_time == prev.hurt_time
        && live.invulnerable == prev.invulnerable
        && live.death_time == prev.death_time
        && live.swell == prev.swell
        && live.ambient_timer == prev.ambient_timer
        && live.random.state() == prev.random.state()
        && live.random.cached_gaussian().map(f64::to_bits)
            == prev.random.cached_gaussian().map(f64::to_bits)
        && live.limb_position.to_bits() == prev.limb_position.to_bits()
        && live.limb_speed.to_bits() == prev.limb_speed.to_bits()
        && live.anim.attack_anim.to_bits() == prev.anim.attack_anim.to_bits()
        && live.extra.anger == prev.extra.anger
        && live.extra.anger_end == prev.extra.anger_end
        && live.extra.counter == prev.extra.counter
        && live.extra.counter2 == prev.extra.counter2
        && live.extra.anim_ticks == prev.extra.anim_ticks
        && live.extra.egg_time == prev.extra.egg_time
        && live.extra.flag == prev.extra.flag
        && live.extra.flag2 == prev.extra.flag2
        && live.extra.sheared == prev.extra.sheared
        && live.extra.color == prev.extra.color
        && live.extra.size == prev.extra.size
        && live.extra.mount == prev.extra.mount
        && live.extra.rider == prev.extra.rider
        && live.extra.leader == prev.extra.leader
        && live.ai.aggressive == prev.ai.aggressive
        && live.extra.profession == prev.extra.profession
        && live.extra.villager_level == prev.extra.villager_level
        && live.extra.variant == prev.extra.variant
        && live.extra.variant2 == prev.extra.variant2
}

pub fn chunk_ticks_eq(live: Option<&ChunkTicks>, cached: &ChunkTicks) -> bool {
    match live {
        None => cached.count() == 0,
        Some(t) => t.count() == cached.count() && t.queued() == cached.queued(),
    }
}

#[inline]
fn srv_opt_arc_ptr_eq<T: ?Sized>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

fn hook_snapshot_eq(a: &Option<HookSnapshot>, b: &Option<HookSnapshot>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.id == y.id
                && x.position[0].to_bits() == y.position[0].to_bits()
                && x.position[1].to_bits() == y.position[1].to_bits()
                && x.position[2].to_bits() == y.position[2].to_bits()
                && x.previous[0].to_bits() == y.previous[0].to_bits()
                && x.previous[1].to_bits() == y.previous[1].to_bits()
                && x.previous[2].to_bits() == y.previous[2].to_bits()
                && x.velocity[0].to_bits() == y.velocity[0].to_bits()
                && x.velocity[1].to_bits() == y.velocity[1].to_bits()
                && x.velocity[2].to_bits() == y.velocity[2].to_bits()
                && x.rng_state == y.rng_state
                && x.nibble == y.nibble
                && x.time_until_lured == y.time_until_lured
                && x.time_until_hooked == y.time_until_hooked
                && x.fish_angle.to_bits() == y.fish_angle.to_bits()
                && x.open_water == y.open_water
                && x.state_bobbing == y.state_bobbing
        }
        _ => false,
    }
}

fn opt_f64x3_eq(a: Option<[f64; 3]>, b: Option<[f64; 3]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x[0].to_bits() == y[0].to_bits()
                && x[1].to_bits() == y[1].to_bits()
                && x[2].to_bits() == y[2].to_bits()
        }
        _ => false,
    }
}

pub fn cow_guest_rare_eq(a: &CowGuestRare, b: &CowGuestRare) -> bool {
    Arc::ptr_eq(&a.dimension, &b.dimension)
        && a.game_mode == b.game_mode
        && a.previous_game_mode == b.previous_game_mode
        && a.flying_speed.to_bits() == b.flying_speed.to_bits()
        && a.allow_flight == b.allow_flight
        && a.shoulders == b.shoulders
        && a.stuck == b.stuck
        && a.bed == b.bed
        && a.vehicle == b.vehicle
        && a.vehicle_order == b.vehicle_order
        && opt_f64x3_eq(a.vehicle_good, b.vehicle_good)
        && opt_f64x3_eq(a.spawn, b.spawn)
        && a.respawn_elsewhere == b.respawn_elsewhere
        && a.last_death == b.last_death
        && a.xp_level == b.xp_level
        && a.xp_progress.to_bits() == b.xp_progress.to_bits()
        && a.xp_total == b.xp_total
        && a.xp_seed == b.xp_seed
        && Arc::ptr_eq(&a.inventory, &b.inventory)
        && Arc::ptr_eq(&a.armor, &b.armor)
        && Arc::ptr_eq(&a.offhand, &b.offhand)
        && Arc::ptr_eq(&a.carried, &b.carried)
        && Arc::ptr_eq(&a.ender_items, &b.ender_items)
        && Arc::ptr_eq(&a.craft_grid, &b.craft_grid)
        && Arc::ptr_eq(&a.craft_result, &b.craft_result)
        && Arc::ptr_eq(&a.effects, &b.effects)
        && a.effects_changes == b.effects_changes
        && Arc::ptr_eq(&a.cooldowns, &b.cooldowns)
        && Arc::ptr_eq(&a.recipe_book, &b.recipe_book)
        && Arc::ptr_eq(&a.advancements, &b.advancements)
        && Arc::ptr_eq(&a.stats, &b.stats)
        && Arc::ptr_eq(&a.stats_ticking, &b.stats_ticking)
        && a.seen_credits == b.seen_credits
        && Arc::ptr_eq(&a.post_effects, &b.post_effects)
        && Arc::ptr_eq(&a.attachments, &b.attachments)
        && Arc::ptr_eq(&a.saved, &b.saved)
        && hook_snapshot_eq(&a.hook, &b.hook)
        && srv_opt_arc_ptr_eq(&a.motion, &b.motion)
        && srv_opt_arc_ptr_eq(&a.play_continuity, &b.play_continuity)
}

pub fn cow_guest_record_eq(a: &CowGuestRecord, b: &CowGuestRecord) -> bool {
    a.uuid == b.uuid
        && a.position[0].to_bits() == b.position[0].to_bits()
        && a.position[1].to_bits() == b.position[1].to_bits()
        && a.position[2].to_bits() == b.position[2].to_bits()
        && a.velocity.x.to_bits() == b.velocity.x.to_bits()
        && a.velocity.y.to_bits() == b.velocity.y.to_bits()
        && a.velocity.z.to_bits() == b.velocity.z.to_bits()
        && a.yaw.to_bits() == b.yaw.to_bits()
        && a.pitch.to_bits() == b.pitch.to_bits()
        && a.head_yaw.to_bits() == b.head_yaw.to_bits()
        && a.on_ground == b.on_ground
        && a.ground == b.ground
        && a.flying == b.flying
        && a.sprinting == b.sprinting
        && a.sneaking == b.sneaking
        && a.fall_flying == b.fall_flying
        && a.sleeping == b.sleeping
        && a.living_flags == b.living_flags
        && a.sleep_timer == b.sleep_timer
        && a.health.to_bits() == b.health.to_bits()
        && a.absorption.to_bits() == b.absorption.to_bits()
        && a.food == b.food
        && a.saturation.to_bits() == b.saturation.to_bits()
        && a.exhaustion.to_bits() == b.exhaustion.to_bits()
        && a.food_timer == b.food_timer
        && a.fire_ticks == b.fire_ticks
        && a.air == b.air
        && a.ticks_frozen == b.ticks_frozen
        && a.fall_distance.to_bits() == b.fall_distance.to_bits()
        && a.selected == b.selected
        && a.effects_tick_count == b.effects_tick_count
        && a.shield_cooldown == b.shield_cooldown
        && a.stats_tick_delta == b.stats_tick_delta
        && a.play_attack_ticks_delta == b.play_attack_ticks_delta
        && Arc::ptr_eq(&a.rare, &b.rare)
}

pub fn cow_level_rare_ptr_eq(a: &CowLevelRare, b: &CowLevelRare) -> bool {
    Arc::ptr_eq(&a.be_ticker_order, &b.be_ticker_order)
        && Arc::ptr_eq(&a.be_asleep, &b.be_asleep)
        && Arc::ptr_eq(&a.block_names, &b.block_names)
        && Arc::ptr_eq(&a.be_attachments, &b.be_attachments)
        && Arc::ptr_eq(&a.world_attachments, &b.world_attachments)
        && Arc::ptr_eq(&a.chest_openers, &b.chest_openers)
        && Arc::ptr_eq(&a.border, &b.border)
        && Arc::ptr_eq(&a.shulker_anims, &b.shulker_anims)
        && Arc::ptr_eq(&a.gateway_anims, &b.gateway_anims)
        && Arc::ptr_eq(&a.fangs, &b.fangs)
        && Arc::ptr_eq(&a.ominous_spawners, &b.ominous_spawners)
        && Arc::ptr_eq(&a.portals_entities, &b.portals_entities)
        && Arc::ptr_eq(&a.lectern_pulses, &b.lectern_pulses)
        && Arc::ptr_eq(&a.lid_openers, &b.lid_openers)
        && Arc::ptr_eq(&a.inhabited_ticking, &b.inhabited_ticking)
        && Arc::ptr_eq(&a.beehive_ticking, &b.beehive_ticking)
        && Arc::ptr_eq(&a.forced_chunks, &b.forced_chunks)
        && Arc::ptr_eq(&a.comparator_outputs, &b.comparator_outputs)
        && Arc::ptr_eq(&a.torch_toggles, &b.torch_toggles)
        && Arc::ptr_eq(&a.moving_pistons, &b.moving_pistons)
        && Arc::ptr_eq(&a.piston_pushes, &b.piston_pushes)
        && Arc::ptr_eq(&a.block_events, &b.block_events)
        && Arc::ptr_eq(&a.hoppers, &b.hoppers)
        && Arc::ptr_eq(&a.orbs, &b.orbs)
        && Arc::ptr_eq(&a.projectiles, &b.projectiles)
        && Arc::ptr_eq(&a.boats, &b.boats)
        && Arc::ptr_eq(&a.tnts, &b.tnts)
        && Arc::ptr_eq(&a.falling, &b.falling)
        && Arc::ptr_eq(&a.paintings, &b.paintings)
        && Arc::ptr_eq(&a.item_frames, &b.item_frames)
        && Arc::ptr_eq(&a.armor_stands, &b.armor_stands)
        && Arc::ptr_eq(&a.cushions, &b.cushions)
        && Arc::ptr_eq(&a.others, &b.others)
        && Arc::ptr_eq(&a.crystals, &b.crystals)
        && srv_opt_arc_ptr_eq(&a.dragon, &b.dragon)
        && Arc::ptr_eq(&a.tridents, &b.tridents)
        && Arc::ptr_eq(&a.rockets, &b.rockets)
        && Arc::ptr_eq(&a.breath_clouds, &b.breath_clouds)
        && Arc::ptr_eq(&a.thrown_potions, &b.thrown_potions)
        && Arc::ptr_eq(&a.knot_ids, &b.knot_ids)
        && Arc::ptr_eq(&a.persist_passenger_slots, &b.persist_passenger_slots)
        && srv_opt_arc_ptr_eq(&a.raids_mem, &b.raids_mem)
        && Arc::ptr_eq(&a.raid_runtime, &b.raid_runtime)
        && Arc::ptr_eq(&a.last_hurt_by_player, &b.last_hurt_by_player)
        && Arc::ptr_eq(&a.love_cause, &b.love_cause)
        && Arc::ptr_eq(&a.died, &b.died)
        && Arc::ptr_eq(&a.spawn_tracker_history, &b.spawn_tracker_history)
        && srv_opt_arc_ptr_eq(&a.sculk_runtime, &b.sculk_runtime)
}

pub fn server_tick_globals_eq(a: &ServerTickGlobals, b: &ServerTickGlobals) -> bool {
    Arc::ptr_eq(&a.anchor_ids, &b.anchor_ids)
        && a.policy == b.policy
        && a.health_rules.difficulty == b.health_rules.difficulty
        && a.health_rules.natural_regeneration == b.health_rules.natural_regeneration
        && a.health_rules.drowning_damage == b.health_rules.drowning_damage
        && a.health_rules.fall_damage == b.health_rules.fall_damage
        && a.health_rules.fire_damage == b.health_rules.fire_damage
        && a.health_rules.freeze_damage == b.health_rules.freeze_damage
        && Arc::ptr_eq(&a.rules, &b.rules)
        && Arc::ptr_eq(&a.border, &b.border)
        && Arc::ptr_eq(&a.bossbars, &b.bossbars)
        && a.sculk_darkness.0.to_bits() == b.sculk_darkness.0.to_bits()
        && a.sculk_darkness.1.to_bits() == b.sculk_darkness.1.to_bits()
        && Arc::ptr_eq(&a.fight_tag, &b.fight_tag)
        && Arc::ptr_eq(&a.trader_tag, &b.trader_tag)
        && Arc::ptr_eq(&a.rand_sequences, &b.rand_sequences)
        && a.difficulty == b.difficulty
        && a.difficulty_locked == b.difficulty_locked
        && a.clock_rate.to_bits() == b.clock_rate.to_bits()
        && a.clock_frozen == b.clock_frozen
        && a.time_rate.to_bits() == b.time_rate.to_bits()
        && a.time_partial.to_bits() == b.time_partial.to_bits()
        && a.time_paused == b.time_paused
        && Arc::ptr_eq(&a.command_clocks, &b.command_clocks)
        && Arc::ptr_eq(&a.command_clocks_ticking, &b.command_clocks_ticking)
        && a.world_spawn == b.world_spawn
        && a.world_spawn_angle[0].to_bits() == b.world_spawn_angle[0].to_bits()
        && a.world_spawn_angle[1].to_bits() == b.world_spawn_angle[1].to_bits()
        && Arc::ptr_eq(&a.tnt_seq, &b.tnt_seq)
        && a.village_siege == b.village_siege
        && Arc::ptr_eq(&a.player_extra, &b.player_extra)
        && Arc::ptr_eq(&a.shoulder_time, &b.shoulder_time)
        && Arc::ptr_eq(&a.fangs, &b.fangs)
        && Arc::ptr_eq(&a.ominous_spawners, &b.ominous_spawners)
        && Arc::ptr_eq(&a.portals_entities, &b.portals_entities)
        && Arc::ptr_eq(&a.end_gateway_cooldowns, &b.end_gateway_cooldowns)
        && Arc::ptr_eq(&a.lectern_pulses, &b.lectern_pulses)
        && Arc::ptr_eq(&a.player_beds, &b.player_beds)
        && a.sleep_seen == b.sleep_seen
        && Arc::ptr_eq(&a.lead_killers, &b.lead_killers)
        && Arc::ptr_eq(&a.lid_openers, &b.lid_openers)
        && Arc::ptr_eq(&a.entity_attachments, &b.entity_attachments)
        && Arc::ptr_eq(&a.player_attachments, &b.player_attachments)
        && Arc::ptr_eq(&a.guest_attachments, &b.guest_attachments)
        && Arc::ptr_eq(&a.scheduled_events, &b.scheduled_events)
        && Arc::ptr_eq(&a.scoreboard, &b.scoreboard)
        && Arc::ptr_eq(&a.command_storage, &b.command_storage)
        && Arc::ptr_eq(&a.stopwatches_elapsed, &b.stopwatches_elapsed)
        && Arc::ptr_eq(&a.cmd_post_effects, &b.cmd_post_effects)
        && Arc::ptr_eq(&a.mob_players, &b.mob_players)
        && a.client_using == b.client_using
        && a.client_use_duration == b.client_use_duration
        && a.client_crossbow_sounds == b.client_crossbow_sounds
}

pub fn empty_inhabited_ticking() -> Arc<Vec<(i32, i32)>> {
    static E: OnceLock<Arc<Vec<(i32, i32)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_beehive_ticking() -> Arc<Vec<(i32, i32, i32)>> {
    static E: OnceLock<Arc<Vec<(i32, i32, i32)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_block_names() -> Arc<FxHashMap<(i32, i32, i32), Tag>> {
    static E: OnceLock<Arc<FxHashMap<(i32, i32, i32), Tag>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(FxHashMap::default())))
}

pub fn empty_be_attachments() -> Arc<Vec<((i32, i32, i32), Attachments)>> {
    static E: OnceLock<Arc<Vec<((i32, i32, i32), Attachments)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_world_attachments() -> Arc<Attachments> {
    static E: OnceLock<Arc<Attachments>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Attachments::default())))
}

pub fn empty_stats_ticking() -> Arc<Vec<(String, String)>> {
    static E: OnceLock<Arc<Vec<(String, String)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_command_clocks_ticking() -> Arc<Vec<String>> {
    static E: OnceLock<Arc<Vec<String>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn cow_capture_guests(
    game: &Game<'_>,
    prev_map: &mut HashMap<u128, CowGuestPrev>,
    prev_slice: &mut Option<Arc<[CowGuestRecord]>>,
    force_full: bool,
) -> (Arc<[CowGuestRecord]>, Vec<u128>) {
    let (raw_guests, online) = capture_guests_snapshot(game);
    let mut out = Vec::with_capacity(raw_guests.len());
    for (uuid, g) in raw_guests {
        let p = prev_map.entry(uuid).or_default();
        let dimension = if let Some(prev) = &p.dimension
            && &**prev == g.dimension.as_str()
        {
            Arc::clone(prev)
        } else {
            let arc: Arc<str> = Arc::from(g.dimension.as_str());
            p.dimension = Some(Arc::clone(&arc));
            arc
        };
        let inventory = if let Some(prev) = &p.inventory
            && **prev == g.inventory
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.inventory);
            p.inventory = Some(Arc::clone(&arc));
            arc
        };
        let armor = if let Some(prev) = &p.armor
            && **prev == g.armor
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.armor);
            p.armor = Some(Arc::clone(&arc));
            arc
        };
        let offhand = if let Some(prev) = &p.offhand
            && **prev == g.offhand
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.offhand);
            p.offhand = Some(Arc::clone(&arc));
            arc
        };
        let carried = if let Some(prev) = &p.carried
            && **prev == g.carried
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.carried);
            p.carried = Some(Arc::clone(&arc));
            arc
        };
        let ender_items = if let Some(prev) = &p.ender_items
            && **prev == g.ender_items
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.ender_items);
            p.ender_items = Some(Arc::clone(&arc));
            arc
        };
        let craft_grid = if let Some(prev) = &p.craft_grid
            && **prev == g.craft_grid
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.craft_grid);
            p.craft_grid = Some(Arc::clone(&arc));
            arc
        };
        let craft_result = if let Some(prev) = &p.craft_result
            && **prev == g.craft_result
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.craft_result);
            p.craft_result = Some(Arc::clone(&arc));
            arc
        };
        let advancements = if let Some(prev) = &p.advancements
            && prev.criteria == g.advancements.criteria
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.advancements);
            p.advancements = Some(Arc::clone(&arc));
            arc
        };
        let (stats, stats_ticking, stats_tick_delta) = if let Some(prev) = &p.stats {
            if **prev == g.stats {
                p.stats_last_delta = 0;
                (
                    Arc::clone(prev),
                    p.stats_ticking
                        .as_ref()
                        .map_or_else(empty_stats_ticking, Arc::clone),
                    0,
                )
            } else if let Some(pt) = &p.stats_ticking
                && let Some(delta) = stats_match_with_ticking(prev, &g.stats, pt)
            {
                p.stats_last_delta = delta;
                (Arc::clone(prev), Arc::clone(pt), delta)
            } else if let Some((keys, delta)) = detect_stats_ticking_keys(
                prev,
                p.stats_last_delta,
                p.stats_ticking.as_deref().map_or(&[], Vec::as_slice),
                &g.stats,
            ) {
                let t_arc = Arc::new(keys);
                p.stats_ticking = Some(Arc::clone(&t_arc));
                p.stats_last_delta = delta;
                (Arc::clone(prev), t_arc, delta)
            } else {
                let arc = Arc::new(g.stats);
                p.stats = Some(Arc::clone(&arc));
                p.stats_ticking = None;
                p.stats_last_delta = 0;
                (arc, empty_stats_ticking(), 0)
            }
        } else {
            let arc = Arc::new(g.stats);
            p.stats = Some(Arc::clone(&arc));
            p.stats_ticking = None;
            p.stats_last_delta = 0;
            (arc, empty_stats_ticking(), 0)
        };
        let post_effects = if let Some(prev) = &p.post_effects
            && **prev == g.post_effects
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.post_effects);
            p.post_effects = Some(Arc::clone(&arc));
            arc
        };
        let saved = if let Some(prev) = &p.saved
            && **prev == g.saved
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.saved);
            p.saved = Some(Arc::clone(&arc));
            arc
        };
        let effects = if g.effects.is_empty() {
            if let Some(prev) = &p.effects
                && prev.is_empty()
            {
                Arc::clone(prev)
            } else {
                static EMPTY_EFF: OnceLock<Arc<Vec<horizon_client::effects::EffectInstance>>> =
                    OnceLock::new();
                let arc = Arc::clone(EMPTY_EFF.get_or_init(|| Arc::new(Vec::new())));
                p.effects = Some(Arc::clone(&arc));
                arc
            }
        } else if let Some(prev) = &p.effects
            && **prev == g.effects
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.effects);
            p.effects = Some(Arc::clone(&arc));
            arc
        };
        let cooldowns = if g.cooldowns.is_empty() {
            if let Some(prev) = &p.cooldowns
                && prev.is_empty()
            {
                Arc::clone(prev)
            } else {
                static EMPTY_CD: OnceLock<Arc<horizon_client::cooldowns::Cooldowns>> =
                    OnceLock::new();
                let arc = Arc::clone(EMPTY_CD.get_or_init(|| Arc::new(Default::default())));
                p.cooldowns = Some(Arc::clone(&arc));
                arc
            }
        } else {
            let same = p.cooldowns.as_ref().is_some_and(|prev| {
                if prev.is_empty() {
                    return false;
                }
                let mut a: Vec<(&str, i32)> = prev.remaining().map(|(k, v)| (k.as_ref(), v)).collect();
                let mut b: Vec<(&str, i32)> = g.cooldowns.remaining().map(|(k, v)| (k.as_ref(), v)).collect();
                if a.len() != b.len() {
                    return false;
                }
                a.sort_unstable();
                b.sort_unstable();
                a == b
            });
            if same {
                Arc::clone(p.cooldowns.as_ref().unwrap())
            } else {
                let arc = Arc::new(g.cooldowns);
                p.cooldowns = Some(Arc::clone(&arc));
                arc
            }
        };
        let attachments = if !force_full
            && let Some(prev) = &p.attachments
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.attachments);
            p.attachments = Some(Arc::clone(&arc));
            arc
        };
        let recipe_book = if !force_full
            && let Some(prev) = &p.recipe_book
            && prev.open == g.recipe_book.open
            && prev.filtering == g.recipe_book.filtering
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.recipe_book);
            p.recipe_book = Some(Arc::clone(&arc));
            arc
        };
        let motion = if force_full || p.motion.is_none() {
            let arc = g.motion.map(Arc::new);
            p.motion = arc.clone();
            arc
        } else {
            p.motion.clone()
        };
        let play_continuity = game.lan.as_ref().and_then(|host| {
            host.hub
                .guests
                .iter()
                .find(|hg| hg.uuid == g.uuid)
                .and_then(|hg| host.rreturn_capture_guest_play_continuity(hg.conn))
        });
        let (play_continuity, play_attack_ticks_delta) = if force_full {
            let arc = play_continuity.map(Arc::new);
            p.play_continuity = arc.clone();
            (arc, 0)
        } else {
            match (play_continuity, &p.play_continuity) {
                (Some(cur), Some(prev)) if **prev == cur => (Some(Arc::clone(prev)), 0),
                (Some(cur), Some(prev)) if guest_play_eq_ignoring_attack_ticks(prev, &cur) => (
                    Some(Arc::clone(prev)),
                    cur.attack_ticks.wrapping_sub(prev.attack_ticks),
                ),
                (Some(cur), _) => {
                    let arc = Arc::new(cur);
                    p.play_continuity = Some(Arc::clone(&arc));
                    (Some(arc), 0)
                }
                (None, _) => {
                    p.play_continuity = None;
                    (None, 0)
                }
            }
        };
        let rare_cand = CowGuestRare {
            dimension,
            game_mode: g.game_mode,
            previous_game_mode: g.previous_game_mode,
            flying_speed: g.flying_speed,
            allow_flight: g.allow_flight,
            shoulders: g.shoulders,
            stuck: g.stuck,
            bed: g.bed,
            vehicle: g.vehicle,
            vehicle_order: g.vehicle_order,
            vehicle_good: g.vehicle_good,
            spawn: g.spawn,
            respawn_elsewhere: g.respawn_elsewhere,
            last_death: g.last_death,
            xp_level: g.xp_level,
            xp_progress: g.xp_progress,
            xp_total: g.xp_total,
            xp_seed: g.xp_seed,
            inventory,
            armor,
            offhand,
            carried,
            ender_items,
            craft_grid,
            craft_result,
            effects,
            effects_changes: g.effects_changes,
            cooldowns,
            recipe_book,
            advancements,
            stats,
            stats_ticking,
            seen_credits: g.seen_credits,
            post_effects,
            attachments,
            saved,
            hook: g.hook,
            motion,
            play_continuity,
        };
        let rare = if let Some(prev_r) = &p.rare
            && cow_guest_rare_eq(prev_r, &rare_cand)
        {
            Arc::clone(prev_r)
        } else {
            let arc = Arc::new(rare_cand);
            p.rare = Some(Arc::clone(&arc));
            arc
        };
        out.push(CowGuestRecord {
            uuid: g.uuid,
            position: g.position,
            velocity: g.velocity,
            yaw: g.yaw,
            pitch: g.pitch,
            head_yaw: g.head_yaw,
            on_ground: g.on_ground,
            ground: g.ground,
            flying: g.flying,
            sprinting: g.sprinting,
            sneaking: g.sneaking,
            fall_flying: g.fall_flying,
            sleeping: g.sleeping,
            living_flags: g.living_flags,
            sleep_timer: g.sleep_timer,
            health: g.health,
            absorption: g.absorption,
            food: g.food,
            saturation: g.saturation,
            exhaustion: g.exhaustion,
            food_timer: g.food_timer,
            fire_ticks: g.fire_ticks,
            air: g.air,
            ticks_frozen: g.ticks_frozen,
            fall_distance: g.fall_distance,
            selected: g.selected,
            effects_tick_count: g.effects_tick_count,
            shield_cooldown: g.shield_cooldown,
            stats_tick_delta,
            play_attack_ticks_delta,
            rare,
        });
    }
    let slice = if let Some(prev_s) = prev_slice.as_ref()
        && prev_s.len() == out.len()
        && prev_s
            .iter()
            .zip(out.iter())
            .all(|(a, b)| cow_guest_record_eq(a, b))
    {
        Arc::clone(prev_s)
    } else {
        let arc: Arc<[CowGuestRecord]> = Arc::from(out.into_boxed_slice());
        *prev_slice = Some(Arc::clone(&arc));
        arc
    };
    (slice, online)
}

pub fn empty_proj(
) -> Arc<horizon_client::join_seq::JoinList<horizon_client::projectiles::Projectile, false>> {
    static E: OnceLock<
        Arc<horizon_client::join_seq::JoinList<horizon_client::projectiles::Projectile, false>>,
    > = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_boats() -> Arc<horizon_client::join_seq::JoinList<horizon_gameplay::boats::Boat, false>> {
    static E: OnceLock<
        Arc<horizon_client::join_seq::JoinList<horizon_gameplay::boats::Boat, false>>,
    > = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_carts(
) -> Arc<horizon_client::join_seq::JoinList<horizon_gameplay::minecarts::Minecart, false>> {
    static E: OnceLock<
        Arc<horizon_client::join_seq::JoinList<horizon_gameplay::minecarts::Minecart, false>>,
    > = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_falling() -> Arc<horizon_client::join_seq::JoinList<Box<super::super::FallingBlock>, false>> {
    static E: OnceLock<Arc<horizon_client::join_seq::JoinList<Box<super::super::FallingBlock>, false>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_others(
) -> Arc<horizon_client::join_seq::ResidentList<super::super::commands::OtherEntity>> {
    static E: OnceLock<
        Arc<horizon_client::join_seq::ResidentList<super::super::commands::OtherEntity>>,
    > = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_fangs() -> Arc<horizon_client::join_seq::ResidentList<super::super::fangs::Fangs>> {
    static E: OnceLock<
        Arc<horizon_client::join_seq::ResidentList<super::super::fangs::Fangs>>,
    > = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_tridents() -> Arc<Vec<TridentSnapshot>> {
    static E: OnceLock<Arc<Vec<TridentSnapshot>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_rockets() -> Arc<Vec<RocketSnapshot>> {
    static E: OnceLock<Arc<Vec<RocketSnapshot>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_breath() -> Arc<Vec<BreathSnapshot>> {
    static E: OnceLock<Arc<Vec<BreathSnapshot>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_thrown_potions() -> Arc<ThrownPotionsSnapshot> {
    static E: OnceLock<Arc<ThrownPotionsSnapshot>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(ThrownPotionsSnapshot::default())))
}

pub fn empty_ominous() -> Arc<Vec<(u32, Tag)>> {
    static E: OnceLock<Arc<Vec<(u32, Tag)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_block_events() -> Arc<VecDeque<BlockEventData>> {
    static E: OnceLock<Arc<VecDeque<BlockEventData>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(VecDeque::new())))
}

pub fn empty_moving_pistons() -> Arc<Vec<(BlockPos, MovingPiston)>> {
    static E: OnceLock<Arc<Vec<(BlockPos, MovingPiston)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_piston_pushes() -> Arc<Vec<(BlockPos, MovingPiston, f32)>> {
    static E: OnceLock<Arc<Vec<(BlockPos, MovingPiston, f32)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_torch_toggles() -> Arc<Vec<(BlockPos, i64)>> {
    static E: OnceLock<Arc<Vec<(BlockPos, i64)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_comparators() -> Arc<FxHashMap<BlockPos, i32>> {
    static E: OnceLock<Arc<FxHashMap<BlockPos, i32>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(FxHashMap::default())))
}

pub fn empty_hoppers() -> Arc<FxHashMap<(i32, i32, i32), super::super::machines::HopperState>> {
    static E: OnceLock<Arc<FxHashMap<(i32, i32, i32), super::super::machines::HopperState>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(FxHashMap::default())))
}

pub fn empty_raids() -> Arc<Raids> {
    static E: OnceLock<Arc<Raids>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Raids::default())))
}

pub fn empty_chest_openers() -> Arc<Vec<((i32, i32, i32), (i32, f64))>> {
    static E: OnceLock<Arc<Vec<((i32, i32, i32), (i32, f64))>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_shulker_anims() -> Arc<Vec<([i32; 3], horizon_client::block_entity_anim::Shulker)>> {
    static E: OnceLock<Arc<Vec<([i32; 3], horizon_client::block_entity_anim::Shulker)>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_gateway_anims() -> Arc<Vec<([i32; 3], horizon_client::block_entity_anim::EndGateway)>> {
    static E: OnceLock<Arc<Vec<([i32; 3], horizon_client::block_entity_anim::EndGateway)>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_portals_entities() -> Arc<HashMap<u32, horizon_client::nether_portal::PortalState>> {
    static E: OnceLock<Arc<HashMap<u32, horizon_client::nether_portal::PortalState>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

pub fn empty_lectern_pulses() -> Arc<Vec<((i32, i32, i32), i32)>> {
    static E: OnceLock<Arc<Vec<((i32, i32, i32), i32)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_lid_openers() -> Arc<HashMap<(i32, i32, i32), i32>> {
    static E: OnceLock<Arc<HashMap<(i32, i32, i32), i32>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

pub fn empty_passenger_slots() -> Arc<HashMap<u32, Vec<super::super::persist::PassengerSlot>>> {
    static E: OnceLock<Arc<HashMap<u32, Vec<super::super::persist::PassengerSlot>>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

pub fn empty_hurt_by_player() -> Arc<HashMap<u32, super::super::combat::PlayerCredit>> {
    static E: OnceLock<Arc<HashMap<u32, super::super::combat::PlayerCredit>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

pub fn empty_love_cause() -> Arc<HashMap<u32, Option<u32>>> {
    static E: OnceLock<Arc<HashMap<u32, Option<u32>>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

pub fn empty_died() -> Arc<HashSet<u32>> {
    static E: OnceLock<Arc<HashSet<u32>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashSet::new())))
}

pub fn empty_command_clocks() -> Arc<BTreeMap<String, (i64, super::super::chat::WorldClock)>> {
    static E: OnceLock<Arc<BTreeMap<String, (i64, super::super::chat::WorldClock)>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(BTreeMap::new())))
}

pub fn empty_scheduled() -> Arc<Vec<Scheduled>> {
    static E: OnceLock<Arc<Vec<Scheduled>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_entity_attachments() -> Arc<FxHashMap<u32, Attachments>> {
    static E: OnceLock<Arc<FxHashMap<u32, Attachments>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(FxHashMap::default())))
}

pub fn empty_guest_attachments() -> Arc<HashMap<u128, Attachments>> {
    static E: OnceLock<Arc<HashMap<u128, Attachments>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

