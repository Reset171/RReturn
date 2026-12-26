use super::super::{Dim, Game, chat::WorldClock};
use super::disk_schema::*;
use super::fangs_ext::rreturn_build_fangs;
use super::hydration_chunks::decode_chunk_ticks_bin;
use super::lan_play_ext::GuestPlayContinuitySnapshot;
use super::ordered_ext::OrderedStateSnapshot;
use super::persistence::encode_chunk_ticks_entry;
use super::policy::RollbackPolicy;
use super::rrtl::RrtlBlob;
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

pub fn guest_play_cont_to_disk(s: &GuestPlayContinuitySnapshot) -> DiskGuestPlayCont {
    DiskGuestPlayCont {
        mining: s.mining,
        destroy_delay: s.destroy_delay,
        digging: s.digging,
        dig_elapsed: s.dig_elapsed,
        has_dig_clock: s.has_dig_clock,
        destroy_pos: s.destroy_pos,
        delayed: s.delayed,
        last_progress: s.last_progress,
        attack_ticks: s.attack_ticks,
        attack_item: s.attack_item.as_deref().map(str::to_owned),
        swing_current: s.swing.current.map(|c| {
            let hd = match c.hand {
                horizon_client::first_person::Hand::Main => 0,
                horizon_client::first_person::Hand::Off => 1,
            };
            (hd, c.animation.kind, c.animation.duration, c.duration_ticks)
        }),
        swing_ticks: s.swing.ticks,
        swing_old_anim: s.swing.old_animation,
        swing_anim: s.swing.animation,
        using: s.using,
        use_duration: s.use_duration,
        use_delay: s.use_delay,
        use_ticks_set: s.use_ticks_set,
        use_start_item: pack_opt_item(&s.use_start_item),
    }
}

pub fn disk_to_guest_play_cont(d: &DiskGuestPlayCont) -> GuestPlayContinuitySnapshot {
    GuestPlayContinuitySnapshot {
        mining: d.mining,
        destroy_delay: d.destroy_delay,
        digging: d.digging,
        dig_elapsed: d.dig_elapsed,
        has_dig_clock: d.has_dig_clock,
        destroy_pos: d.destroy_pos,
        delayed: d.delayed,
        last_progress: d.last_progress,
        attack_ticks: d.attack_ticks,
        attack_item: d.attack_item.as_deref().map(Arc::from),
        swing: SwingState {
            current: d.swing_current.map(|(hd, kind, dur, dt)| SwingDescription {
                hand: if hd == 0 {
                    horizon_client::first_person::Hand::Main
                } else {
                    horizon_client::first_person::Hand::Off
                },
                animation: SwingAnimation { kind, duration: dur },
                duration_ticks: dt,
            }),
            ticks: d.swing_ticks,
            old_animation: d.swing_old_anim,
            animation: d.swing_anim,
        },
        using: d.using,
        use_duration: d.use_duration,
        use_delay: d.use_delay,
        use_ticks_set: d.use_ticks_set,
        use_start_item: unpack_opt_item(&d.use_start_item),
    }
}

pub fn cow_guest_to_disk(g: &CowGuestRecord) -> DiskCowGuest {
    let fx_holder = PlayerEffects {
        list: (*g.effects).clone(),
        ..Default::default()
    };
    let effects = fx_holder
        .saved()
        .iter()
        .map(DiskSavedEffect::from_live)
        .collect();
    let cooldowns = extract_active_cooldowns(&g.cooldowns)
        .into_iter()
        .map(|(grp, ticks)| (grp.to_string(), ticks))
        .collect();
    let meta = DiskGuestMeta {
        uuid: g.uuid,
        dimension: g.dimension.as_ref().to_owned(),
        position: g.position,
        velocity: [g.velocity.x, g.velocity.y, g.velocity.z],
        yaw: g.yaw,
        pitch: g.pitch,
        head_yaw: g.head_yaw,
        on_ground: g.on_ground,
        ground_horizontal_collision: g.ground.horizontal_collision,
        ground_no_blocks: g.ground.on_ground_no_blocks,
        supporting_block: g.ground.supporting_block.map(|p| [p.x, p.y, p.z]),
        game_mode: g.game_mode,
        previous_game_mode: g.previous_game_mode,
        flying: g.flying,
        flying_speed: g.flying_speed,
        allow_flight: g.allow_flight,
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
        xp_level: g.xp_level,
        xp_progress: g.xp_progress,
        xp_total: g.xp_total,
        xp_seed: g.xp_seed,
        selected: g.selected as u32,
        inventory: items_to_raw_nbt(&g.inventory),
        armor: [
            pack_opt_item(&g.armor[0]),
            pack_opt_item(&g.armor[1]),
            pack_opt_item(&g.armor[2]),
            pack_opt_item(&g.armor[3]),
        ],
        offhand: pack_opt_item(&g.offhand),
        carried: pack_opt_item(&g.carried),
        craft_grid: [
            pack_opt_item(&g.craft_grid[0]),
            pack_opt_item(&g.craft_grid[1]),
            pack_opt_item(&g.craft_grid[2]),
            pack_opt_item(&g.craft_grid[3]),
        ],
        craft_result: pack_opt_item(&g.craft_result),
        ender_items: items_to_raw_nbt(&g.ender_items),
        shield_cooldown: g.shield_cooldown,
        cooldowns,
        seen_credits: g.seen_credits,
        post_effects: (*g.post_effects).clone(),
        effects,
        effects_tick_count: g.effects_tick_count,
        effects_changes: g.effects_changes,
        advancements: g.advancements.criteria.clone(),
        stats: (*g.stats).clone(),
        hook: g.hook.as_ref().map(DiskHookMeta::from),
    };
    let rb = &g.recipe_book;
    DiskCowGuest {
        meta,
        dimension: g.dimension.as_ref().to_owned(),
        velocity: [g.velocity.x, g.velocity.y, g.velocity.z],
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
        craft_grid: items_to_raw_nbt(&g.craft_grid[..]),
        craft_result: pack_opt_item(&g.craft_result),
        effects_tick_count: g.effects_tick_count,
        effects_changes: g.effects_changes,
        inventory: items_to_raw_nbt(&g.inventory),
        armor: items_to_raw_nbt(&g.armor[..]),
        offhand: pack_opt_item(&g.offhand),
        carried: pack_opt_item(&g.carried),
        ender_items: items_to_raw_nbt(&g.ender_items),
        selected: g.selected,
        attachments_nbt: pack_tag_bytes(&Tag::Compound(g.attachments.to_nbt())),
        saved_nbt: g.saved.as_ref().as_ref().map(pack_tag_bytes),
        stats: (*g.stats).clone(),
        recipe_book: (
            rb.open[0],
            rb.open[1],
            rb.open[2],
            rb.open[3],
            rb.filtering[0],
            rb.filtering[1],
            rb.filtering[2],
            rb.filtering[3],
            rb.recipes.iter().cloned().collect(),
            rb.to_be_displayed.iter().cloned().collect(),
        ),
        play_continuity: g.play_continuity.as_deref().map(guest_play_cont_to_disk),
    }
}

pub fn disk_to_cow_guest(d: &DiskCowGuest) -> CowGuestRecord {
    let m = &d.meta;
    let saved_fx: Vec<SavedEffect> = m.effects.iter().map(DiskSavedEffect::to_live).collect();
    let fx = PlayerEffects::from_saved(&saved_fx);
    let mut cds = Cooldowns::default();
    for (grp, ticks) in &m.cooldowns {
        if *ticks > 0 {
            cds.add(Arc::from(grp.as_str()), *ticks);
        }
    }
    let armor_v = items_from_raw_nbt(&d.armor);
    let armor: [Option<ItemStack>; 4] = [
        armor_v.first().cloned().flatten(),
        armor_v.get(1).cloned().flatten(),
        armor_v.get(2).cloned().flatten(),
        armor_v.get(3).cloned().flatten(),
    ];
    let cg_v = items_from_raw_nbt(&d.craft_grid);
    let craft_grid: [Option<ItemStack>; 4] = [
        cg_v.first().cloned().flatten(),
        cg_v.get(1).cloned().flatten(),
        cg_v.get(2).cloned().flatten(),
        cg_v.get(3).cloned().flatten(),
    ];
    let mut att = ResidentAttachments::default();
    if let Some(Tag::Compound(c)) = unpack_tag_bytes(&d.attachments_nbt) {
        *att = Attachments::from_nbt(c);
    }
    let rb = &d.recipe_book;
    let recipe_book = RecipeBookSettings {
        open: [rb.0, rb.1, rb.2, rb.3],
        filtering: [rb.4, rb.5, rb.6, rb.7],
        recipes: rb.8.iter().cloned().collect::<BTreeSet<_>>(),
        to_be_displayed: rb.9.iter().cloned().collect::<BTreeSet<_>>(),
        ..RecipeBookSettings::default()
    };
    CowGuestRecord {
        uuid: m.uuid,
        dimension: Arc::from(d.dimension.as_str()),
        position: m.position,
        velocity: Vec3::new(d.velocity[0], d.velocity[1], d.velocity[2]),
        yaw: m.yaw,
        pitch: m.pitch,
        head_yaw: m.head_yaw,
        on_ground: m.on_ground,
        ground: GroundState {
            on_ground: m.on_ground,
            horizontal_collision: m.ground_horizontal_collision,
            on_ground_no_blocks: m.ground_no_blocks,
            supporting_block: m.supporting_block.map(|p| BlockPos::new(p[0], p[1], p[2])),
        },
        game_mode: m.game_mode,
        previous_game_mode: m.previous_game_mode,
        flying: m.flying,
        flying_speed: m.flying_speed,
        allow_flight: m.allow_flight,
        sprinting: m.sprinting,
        sneaking: m.sneaking,
        fall_flying: m.fall_flying,
        sleeping: m.sleeping,
        shoulders: d.shoulders,
        living_flags: d.living_flags,
        stuck: d.stuck,
        bed: d.bed,
        sleep_timer: d.sleep_timer,
        vehicle: d.vehicle,
        vehicle_order: d.vehicle_order,
        vehicle_good: d.vehicle_good,
        spawn: d.spawn,
        respawn_elsewhere: d.respawn_elsewhere.clone(),
        last_death: d.last_death.clone(),
        health: m.health,
        absorption: m.absorption,
        food: m.food,
        saturation: m.saturation,
        exhaustion: m.exhaustion,
        food_timer: m.food_timer,
        fire_ticks: m.fire_ticks,
        air: m.air,
        ticks_frozen: m.ticks_frozen,
        fall_distance: m.fall_distance,
        xp_level: m.xp_level,
        xp_progress: m.xp_progress,
        xp_total: m.xp_total,
        xp_seed: m.xp_seed,
        inventory: Arc::new(items_from_raw_nbt(&d.inventory)),
        armor: Arc::new(armor),
        offhand: Arc::new(unpack_opt_item(&d.offhand)),
        carried: Arc::new(unpack_opt_item(&d.carried)),
        ender_items: Arc::new(items_from_raw_nbt(&d.ender_items)),
        selected: d.selected,
        craft_grid: Arc::new(craft_grid),
        craft_result: Arc::new(unpack_opt_item(&d.craft_result)),
        effects: Arc::new(fx.list),
        effects_tick_count: d.effects_tick_count,
        effects_changes: d.effects_changes,
        shield_cooldown: m.shield_cooldown,
        cooldowns: Arc::new(cds),
        recipe_book: Arc::new(recipe_book),
        advancements: Arc::new(Progress {
            criteria: m.advancements.clone(),
            memo: None,
        }),
        stats: Arc::new(d.stats.clone()),
        seen_credits: m.seen_credits,
        post_effects: Arc::new(m.post_effects.clone()),
        attachments: Arc::new(att),
        saved: Arc::new(d.saved_nbt.as_deref().and_then(unpack_tag_bytes)),
        hook: m.hook.clone().map(HookSnapshot::from),
        motion: None,
        play_continuity: d
            .play_continuity
            .as_ref()
            .map(|c| Arc::new(disk_to_guest_play_cont(c))),
    }
}

pub fn server_tick_to_disk(
    game: &Game<'_>,
    t: &ServerTickRecord,
    prev: Option<&ServerTickRecord>,
    chunk_caches: &mut HashMap<Dim, HashMap<(i32, i32), Arc<Chunk>>>,
    dropped_caches: &mut HashMap<
        Dim,
        (
            HashMap<u32, (Arc<super::super::ItemEntity>, i64, bool)>,
            Vec<u32>,
        ),
    >,
    carts_caches: &mut HashMap<
        Dim,
        (
            HashMap<u32, (Arc<horizon_gameplay::minecarts::Minecart>, i64, bool)>,
            Vec<u32>,
        ),
    >,
    sec_pool: &mut DiskSectionPoolEncoder,
    omit_mobs: Option<&HashMap<Dim, HashSet<u32>>>,
) -> DiskServerTick {
    let command_storage = cow_field_if_changed(
        prev.map(|p| &p.command_storage),
        &t.command_storage,
        |s| {
            s.keys()
                .into_iter()
                .map(|k| {
                    let tag = s.get(&k);
                    (k, pack_tag_bytes(&tag))
                })
                .collect()
        },
    );
    let levels = t
        .levels
        .iter()
        .map(|(dim, lrec)| {
            let cache = chunk_caches.entry(*dim).or_default();
            let d_cache = dropped_caches.entry(*dim).or_default();
            let c_cache = carts_caches.entry(*dim).or_default();
            let prev_lvl = prev.and_then(|p| p.levels.iter().find(|(pd, _)| pd == dim).map(|(_, l)| l));
            (
                dim.id().to_owned(),
                cow_level_to_disk(
                    game,
                    *dim,
                    lrec,
                    prev_lvl,
                    t.game_time,
                    cache,
                    d_cache,
                    c_cache,
                    sec_pool,
                    omit_mobs.and_then(|m| m.get(dim)),
                ),
            )
        })
        .collect();
    DiskServerTick {
        anchor_ids: t.anchor_ids.iter().copied().collect(),
        policy: DiskPolicy::from(t.policy),
        game_time: t.game_time,
        day_time: t.day_time,
        weather: weather_to_disk(t.weather),
        health_rules: DiskHealthRules::from_live(t.health_rules),
        rules_nbt: cow_field_if_changed(prev.map(|p| &p.rules), &t.rules, |r| {
            pack_tag_bytes(&r.to_nbt().tag)
        }),
        border_nbt: cow_field_if_changed(prev.map(|p| &p.border), &t.border, |b| {
            pack_tag_bytes(&b.pack())
        }),
        bossbars_nbt: cow_field_if_changed(prev.map(|p| &p.bossbars), &t.bossbars, pack_tag_bytes),
        sculk_tracker_nbt: pack_tag_bytes(&t.sculk_tracker.to_nbt()),
        sculk_darkness: t.sculk_darkness,
        fight_tag: t.fight_tag.as_ref().as_ref().map(pack_tag_bytes),
        trader_tag: t.trader_tag.as_ref().as_ref().map(pack_tag_bytes),
        rand_sequences_nbt: cow_field_if_changed(
            prev.map(|p| &p.rand_sequences),
            &t.rand_sequences,
            |rs| pack_tag_bytes(&rs.to_nbt()),
        ),
        difficulty: t.difficulty,
        difficulty_locked: t.difficulty_locked,
        clock_rate: t.clock_rate,
        clock_frozen: t.clock_frozen,
        time_rate: t.time_rate,
        time_partial: t.time_partial,
        time_paused: t.time_paused,
        command_clocks: t
            .command_clocks
            .iter()
            .map(|(k, (ticks, c))| (k.clone(), *ticks, c.partial, c.rate, c.paused))
            .collect(),
        world_spawn: t.world_spawn,
        world_spawn_angle: t.world_spawn_angle,
        next_entity: t.next_entity,
        ticked_entities_through: t.ticked_entities_through,
        det_rng_uniquifier: t.det_rng_uniquifier,
        tnt_seq: (*t.tnt_seq).clone(),
        cat_tick: t.cat_tick,
        phantom_tick: t.phantom_tick,
        patrol_next_tick: t.patrol_next_tick,
        trader_tick_delay: t.trader_tick_delay,
        trader_dirty: t.trader_dirty,
        village_siege: DiskVillageSiege {
            tonight: t.village_siege.tonight,
            set_up: t.village_siege.set_up,
            zombies_to_spawn: t.village_siege.zombies_to_spawn,
            next_spawn_time: t.village_siege.next_spawn_time,
            spot: t.village_siege.spot,
        },
        player_extra: t.player_extra.as_ref().as_ref().map(pack_tag_bytes),
        shoulder_time: t.shoulder_time.iter().map(|(&k, &v)| (k, v)).collect(),
        fangs: cow_field_if_changed(prev.map(|p| &p.fangs), &t.fangs, |v| {
            v.iter()
                .map(|fg| DiskFangsEntry {
                    id: fg.id,
                    pos: fg.pos,
                    yaw: fg.yaw,
                    warmup: fg.warmup,
                    life: fg.life,
                    owner: fg.owner,
                    owner_uuid: fg.owner_uuid,
                    started: fg.started,
                    velocity: fg.velocity.map(|vel| [vel.x, vel.y, vel.z]),
                })
                .collect()
        }),
        ominous_spawners: cow_field_if_changed(
            prev.map(|p| &p.ominous_spawners),
            &t.ominous_spawners,
            |v| v.iter().map(|(id, tg)| (*id, pack_tag_bytes(tg))).collect(),
        ),
        portals_entities: cow_field_if_changed(
            prev.map(|p| &p.portals_entities),
            &t.portals_entities,
            |m| {
                m.iter()
                    .map(|(&id, &st)| {
                        let (cd, proc) = portal_to_disk(st);
                        (id, cd, proc)
                    })
                    .collect()
            },
        ),
        end_gateway_cooldowns: cow_field_if_changed(
            prev.map(|p| &p.end_gateway_cooldowns),
            &t.end_gateway_cooldowns,
            |m| m.iter().map(|(&id, &cd)| (id, cd)).collect(),
        ),
        lectern_pulses: cow_field_if_changed(
            prev.map(|p| &p.lectern_pulses),
            &t.lectern_pulses,
            |m| m.iter().map(|&((x, y, z), v)| ([x, y, z], v)).collect(),
        ),
        player_beds: t
            .player_beds
            .iter()
            .map(|&(d, p)| (d.id().to_owned(), p))
            .collect(),
        sleep_seen: t.sleep_seen,
        lead_killers: cow_field_if_changed(
            prev.map(|p| &p.lead_killers),
            &t.lead_killers,
            |m| {
                m.iter()
                    .map(|(&id, &(u, d))| (id, u, d.id().to_owned()))
                    .collect()
            },
        ),
        lid_openers: cow_field_if_changed(prev.map(|p| &p.lid_openers), &t.lid_openers, |m| {
            m.iter().map(|(&(x, y, z), &c)| ([x, y, z], c)).collect()
        }),
        entity_attachments: cow_field_if_changed(
            prev.map(|p| &p.entity_attachments),
            &t.entity_attachments,
            |m| {
                m.iter()
                    .map(|(&id, att)| (id, pack_tag_bytes(&Tag::Compound(att.to_nbt()))))
                    .collect()
            },
        ),
        player_attachments: cow_field_if_changed(
            prev.map(|p| &p.player_attachments),
            &t.player_attachments,
            |pa| pack_tag_bytes(&Tag::Compound(pa.to_nbt())),
        ),
        guest_attachments: cow_field_if_changed(
            prev.map(|p| &p.guest_attachments),
            &t.guest_attachments,
            |m| {
                m.iter()
                    .map(|(&u, att)| (u, pack_tag_bytes(&Tag::Compound(att.to_nbt()))))
                    .collect()
            },
        ),
        scheduled_events: cow_field_if_changed(
            prev.map(|p| &p.scheduled_events),
            &t.scheduled_events,
            |v| v.iter().map(|s| (s.id.clone(), s.time, s.seq)).collect(),
        ),
        scoreboard_nbt: cow_field_if_changed(prev.map(|p| &p.scoreboard), &t.scoreboard, |sb| {
            pack_tag_bytes(&sb.pack())
        }),
        command_storage,
        stopwatches_elapsed: cow_field_if_changed(
            prev.map(|p| &p.stopwatches_elapsed),
            &t.stopwatches_elapsed,
            |s| s.clone(),
        ),
        cmd_post_effects: cow_field_if_changed(
            prev.map(|p| &p.cmd_post_effects),
            &t.cmd_post_effects,
            |v| v.clone(),
        ),
        guests: t.guests.iter().map(cow_guest_to_disk).collect(),
        levels,
        mob_players: cow_field_if_changed(prev.map(|p| &p.mob_players), &t.mob_players, |m| {
            m.iter().map(|(&k, &v)| (k, v)).collect()
        }),
        client_using: t.client_using,
        client_use_duration: t.client_use_duration,
        client_crossbow_sounds: t.client_crossbow_sounds,
    }
}

