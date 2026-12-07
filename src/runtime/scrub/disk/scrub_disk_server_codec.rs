use super::super::{Dim, Game, chat::WorldClock, functions::Scheduled};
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
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn guest_play_cont_to_disk(s: &GuestPlayContinuitySnapshot) -> DiskGuestPlayCont {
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

fn disk_to_guest_play_cont(d: &DiskGuestPlayCont) -> GuestPlayContinuitySnapshot {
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
    sec_pool: &mut DiskSectionPoolEncoder,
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
            let prev_lvl = prev.and_then(|p| p.levels.iter().find(|(pd, _)| pd == dim).map(|(_, l)| l));
            (
                dim.id().to_owned(),
                cow_level_to_disk(game, *dim, lrec, prev_lvl, t.game_time, cache, sec_pool),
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

pub fn disk_to_server_tick(
    game: &Game<'_>,
    d: &DiskServerTick,
    prev: Option<&ServerTickRecord>,
    sec_pool: &[Arc<Section>],
    world_seed: i64,
) -> ServerTickRecord {
    let rules = cow_decode_or_prev_with(
        prev.map(|p| &p.rules),
        d.rules_nbt.as_ref(),
        |bytes| {
            let mut r = unpack_tag_bytes(bytes)
                .map(|t| GameRules::from_nbt(&t))
                .unwrap_or_default();
            r.rebind_registry(Arc::clone(game.ui.rules.registry()));
            r
        },
        || {
            let mut r = GameRules::default();
            r.rebind_registry(Arc::clone(game.ui.rules.registry()));
            r
        },
    );
    let player_attachments = cow_decode_or_prev(
        prev.map(|p| &p.player_attachments),
        d.player_attachments.as_ref(),
        |bytes| {
            let mut pa = ResidentAttachments::default();
            if let Some(Tag::Compound(c)) = unpack_tag_bytes(bytes) {
                *pa = Attachments::from_nbt(c);
            }
            pa
        },
    );
    let command_storage = cow_decode_or_prev(
        prev.map(|p| &p.command_storage),
        d.command_storage.as_ref(),
        |list| {
            let mut cs = CommandStorage::default();
            for (k, bytes) in list {
                if let Some(t) = unpack_tag_bytes(bytes) {
                    cs.set(k, t);
                }
            }
            cs
        },
    );
    ServerTickRecord {
        anchor_ids: Arc::new(d.anchor_ids.iter().copied().collect()),
        policy: RollbackPolicy::from(d.policy),
        game_time: d.game_time,
        day_time: d.day_time,
        weather: disk_to_weather(&d.weather),
        health_rules: d.health_rules.to_live(d.difficulty),
        rules,
        border: cow_decode_or_prev(prev.map(|p| &p.border), d.border_nbt.as_ref(), |bytes| {
            unpack_tag_bytes(bytes)
                .map(|t| WorldBorder::unpack(&t))
                .unwrap_or_default()
        }),
        bossbars: cow_decode_or_prev_with(
            prev.map(|p| &p.bossbars),
            d.bossbars_nbt.as_ref(),
            |bytes| {
                unpack_tag_bytes(bytes).unwrap_or_else(|| Tag::Compound(Default::default()))
            },
            || Tag::Compound(Default::default()),
        ),
        sculk_tracker: unpack_tag_bytes(&d.sculk_tracker_nbt)
            .map(|t| WardenSpawnTracker::from_nbt(&t))
            .unwrap_or_default(),
        sculk_darkness: d.sculk_darkness,
        fight_tag: Arc::new(d.fight_tag.as_deref().and_then(unpack_tag_bytes)),
        trader_tag: Arc::new(d.trader_tag.as_deref().and_then(unpack_tag_bytes)),
        rand_sequences: cow_decode_or_prev(
            prev.map(|p| &p.rand_sequences),
            d.rand_sequences_nbt.as_ref(),
            |bytes| {
                unpack_tag_bytes(bytes)
                    .map(|t| RandomSequences::from_nbt(&t))
                    .unwrap_or_default()
            },
        ),
        difficulty: d.difficulty,
        difficulty_locked: d.difficulty_locked,
        clock_rate: d.clock_rate,
        clock_frozen: d.clock_frozen,
        time_rate: d.time_rate,
        time_partial: d.time_partial,
        time_paused: d.time_paused,
        command_clocks: Arc::new(
            d.command_clocks
                .iter()
                .map(|(k, ticks, partial, rate, paused)| {
                    (
                        k.clone(),
                        (
                            *ticks,
                            WorldClock {
                                partial: *partial,
                                rate: *rate,
                                paused: *paused,
                            },
                        ),
                    )
                })
                .collect(),
        ),
        world_spawn: d.world_spawn,
        world_spawn_angle: d.world_spawn_angle,
        next_entity: d.next_entity,
        ticked_entities_through: d.ticked_entities_through,
        det_rng_uniquifier: d.det_rng_uniquifier,
        ordered_state: OrderedStateSnapshot::default(),
        cat_tick: d.cat_tick,
        phantom_tick: d.phantom_tick,
        patrol_next_tick: d.patrol_next_tick,
        trader_tick_delay: d.trader_tick_delay,
        trader_dirty: d.trader_dirty,
        village_siege: VillageSiegeSnapshot {
            tonight: d.village_siege.tonight,
            set_up: d.village_siege.set_up,
            zombies_to_spawn: d.village_siege.zombies_to_spawn,
            next_spawn_time: d.village_siege.next_spawn_time,
            spot: d.village_siege.spot,
        },
        player_extra: Arc::new(d.player_extra.as_deref().and_then(unpack_tag_bytes)),
        shoulder_time: Arc::new(d.shoulder_time.iter().copied().collect()),
        fangs: cow_decode_or_prev(prev.map(|p| &p.fangs), d.fangs.as_ref(), |v| {
            v.iter()
                .map(|fg| {
                    rreturn_build_fangs(
                        fg.id,
                        fg.pos,
                        fg.yaw,
                        fg.warmup,
                        fg.life,
                        fg.owner,
                        fg.started,
                        fg.velocity,
                    )
                })
                .collect()
        }),
        ominous_spawners: cow_decode_or_prev(
            prev.map(|p| &p.ominous_spawners),
            d.ominous_spawners.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(id, bytes)| unpack_tag_bytes(bytes).map(|t| (*id, t)))
                    .collect()
            },
        ),
        portals_entities: cow_decode_or_prev(
            prev.map(|p| &p.portals_entities),
            d.portals_entities.as_ref(),
            |v| {
                v.iter()
                    .map(|&(id, cd, proc)| (id, disk_to_portal((cd, proc))))
                    .collect()
            },
        ),
        end_gateway_cooldowns: cow_decode_or_prev(
            prev.map(|p| &p.end_gateway_cooldowns),
            d.end_gateway_cooldowns.as_ref(),
            |v| v.iter().copied().collect(),
        ),
        lectern_pulses: cow_decode_or_prev(
            prev.map(|p| &p.lectern_pulses),
            d.lectern_pulses.as_ref(),
            |v| v.iter().map(|&(p, t)| ((p[0], p[1], p[2]), t)).collect(),
        ),
        player_beds: Arc::new(
            d.player_beds
                .iter()
                .map(|(dim, p)| (Dim::from_id(dim), *p))
                .collect(),
        ),
        sleep_seen: d.sleep_seen,
        lead_killers: cow_decode_or_prev(
            prev.map(|p| &p.lead_killers),
            d.lead_killers.as_ref(),
            |v| {
                v.iter()
                    .map(|(id, u, dim)| (*id, (*u, Dim::from_id(dim))))
                    .collect()
            },
        ),
        lid_openers: cow_decode_or_prev(
            prev.map(|p| &p.lid_openers),
            d.lid_openers.as_ref(),
            |v| v.iter().map(|&(p, c)| ((p[0], p[1], p[2]), c)).collect(),
        ),
        entity_attachments: cow_decode_or_prev(
            prev.map(|p| &p.entity_attachments),
            d.entity_attachments.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(id, bytes)| match unpack_tag_bytes(bytes) {
                        Some(Tag::Compound(c)) => Some((*id, Attachments::from_nbt(c))),
                        _ => None,
                    })
                    .collect()
            },
        ),
        player_attachments,
        guest_attachments: cow_decode_or_prev(
            prev.map(|p| &p.guest_attachments),
            d.guest_attachments.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(u, bytes)| match unpack_tag_bytes(bytes) {
                        Some(Tag::Compound(c)) => Some((*u, Attachments::from_nbt(c))),
                        _ => None,
                    })
                    .collect()
            },
        ),
        scheduled_events: cow_decode_or_prev(
            prev.map(|p| &p.scheduled_events),
            d.scheduled_events.as_ref(),
            |v| {
                v.iter()
                    .map(|(id, time, seq)| Scheduled {
                        id: id.clone(),
                        time: *time,
                        seq: *seq,
                    })
                    .collect()
            },
        ),
        scoreboard: cow_decode_or_prev(
            prev.map(|p| &p.scoreboard),
            d.scoreboard_nbt.as_ref(),
            |bytes| {
                unpack_tag_bytes(bytes)
                    .map(|t| Scoreboard::unpack(&t))
                    .unwrap_or_default()
            },
        ),
        command_storage,
        stopwatches_elapsed: cow_decode_or_prev(
            prev.map(|p| &p.stopwatches_elapsed),
            d.stopwatches_elapsed.as_ref(),
            |s| s.clone(),
        ),
        cmd_post_effects: cow_decode_or_prev(
            prev.map(|p| &p.cmd_post_effects),
            d.cmd_post_effects.as_ref(),
            |v| v.clone(),
        ),
        guests: d.guests.iter().map(disk_to_cow_guest).collect(),
        levels: d
            .levels
            .iter()
            .map(|(dim, dl)| {
                let d_id = Dim::from_id(dim);
                let prev_lvl = prev.and_then(|p| p.levels.iter().find(|(pd, _)| *pd == d_id).map(|(_, l)| l));
                (
                    d_id,
                    disk_to_cow_level(game, dl, prev_lvl, sec_pool, world_seed),
                )
            })
            .collect(),
        mob_players: cow_decode_or_prev(
            prev.map(|p| &p.mob_players),
            d.mob_players.as_ref(),
            |v| v.iter().copied().collect(),
        ),
        client_using: d.client_using,
        client_use_duration: d.client_use_duration,
        client_crossbow_sounds: d.client_crossbow_sounds,
    }
}

pub fn server_seg_to_disk(game: &Game<'_>, seg: &ServerSegment) -> DiskServerSegPayload {
    let mut chunk_caches: HashMap<Dim, HashMap<(i32, i32), Arc<Chunk>>> = HashMap::new();
    let mut sec_pool = DiskSectionPoolEncoder::default();
    let facts = game.res.facts();
    let reg = Some(game.pack.assets.registry);
    let mut header_chunks = Vec::with_capacity(seg.header_chunks.len());
    for (&dim, map) in &seg.header_chunks {
        let cache = chunk_caches.entry(dim).or_default();
        let mut entries = Vec::with_capacity(map.len());
        for (&pos, ch) in map.iter() {
            cache.insert(pos, Arc::clone(ch));
            entries.push((pos, pooled_chunk_to_disk(ch, &mut sec_pool)));
        }
        header_chunks.push((dim.id().to_owned(), entries));
    }
    let mut header_chunk_block_ticks = Vec::new();
    let mut header_chunk_fluid_ticks = Vec::new();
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
    let mut header_block_entities = Vec::with_capacity(seg.header_block_entities.len());
    for (&dim, map) in &seg.header_block_entities {
        let cache = chunk_caches.entry(dim).or_default();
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
                    cache
                        .get(&key)
                        .or_else(|| live_chunks.and_then(|m| m.get(&key)))
                        .map(|c| facts.get(c.block(pos.0 & 15, pos.1, pos.2 & 15)).name.as_ref().to_owned())
                        .unwrap_or_else(|| "minecraft:stone".to_owned())
                };
                encode_be_for_disk(pos, be, &bn)
            })
            .collect();
        header_block_entities.push((dim.id().to_owned(), list));
    }
    let header_mobs = seg
        .header_mobs
        .iter()
        .map(|(&dim, list)| {
            (
                dim.id().to_owned(),
                list.iter().map(|m| mob_full_to_disk(m, None, reg)).collect(),
            )
        })
        .collect();
    let header_persist_raw = seg
        .header_persist_raw
        .iter()
        .map(|(&dim, map)| {
            (
                dim.id().to_owned(),
                map.iter().map(|(&id, t)| (id, pack_tag_bytes(t))).collect(),
            )
        })
        .collect();
    let header_persist_uuids = seg
        .header_persist_uuids
        .iter()
        .map(|(&dim, map)| (dim.id().to_owned(), map.iter().map(|(&id, &u)| (id, u)).collect()))
        .collect();
    let header_inhabited = seg
        .header_inhabited
        .iter()
        .map(|(&dim, map)| (dim.id().to_owned(), map.iter().map(|(&k, &v)| (k, v)).collect()))
        .collect();
    let sealed_mob_patches_blob = match &seg.sealed_mob_patches {
        Some(RrtlBlob::RamLz4 { data, raw_len }) => Some((data.clone(), *raw_len)),
        _ => None,
    };
    let mut ticks = Vec::with_capacity(seg.ticks.len());
    let mut prev_tick: Option<&ServerTickRecord> = None;
    for t in &seg.ticks {
        ticks.push(server_tick_to_disk(
            game,
            t,
            prev_tick,
            &mut chunk_caches,
            &mut sec_pool,
        ));
        prev_tick = Some(t);
    }
    DiskServerSegPayload {
        seg_id: seg.seg_id,
        branch_id: seg.branch_id,
        parent_seg_id: seg.parent_seg_id,
        is_keyframe: seg.is_keyframe,
        start_tick: seg.start_tick,
        end_tick: seg.end_tick,
        dim_table: seg.dim_table.iter().map(|d| d.id().to_owned()).collect(),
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
        let mut map = FxHashMap::default();
        for (pos, pc) in list {
            if let Some(ch) = disk_to_pooled_chunk(pc, &decoded_sec_pool) {
                map.insert(*pos, Arc::new(ch));
            }
        }
        header_chunks.insert(Dim::from_id(dim_id), Arc::new(map));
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
        dim_table: d.dim_table.iter().map(|s| Dim::from_id(s)).collect(),
        header_chunks,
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
        .filter(|(key, _)| u.history.contains_key(*key))
        .map(|(&(dim, cx, cz), b)| {
            encode_entry(
                &mut sec_pool,
                dim,
                cx,
                cz,
                b.first_seen_tick,
                &b.chunk,
                &b.block_entities,
                &b.block_names,
                &b.entities,
            )
        })
        .collect();
    let last_seen = u
        .last_seen_chunks
        .iter()
        .filter(|(key, _)| u.history.contains_key(*key))
        .map(|(&key @ (dim, cx, cz), ch)| {
            let opt_chunk = if u.baselines.get(&key).is_some_and(|b| Arc::ptr_eq(&b.chunk, ch)) {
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
                    chunk: Arc::new(ch),
                    block_entities: decode_bes(&e.block_entities),
                    block_names: decode_bnames(&e.block_names),
                    entities: disk_to_unloaded_entities(game, &e.entities),
                },
            );
        }
    }
    for (dim, cx, cz, opt_dc) in &d.last_seen {
        let key = (Dim::from_id(dim), *cx, *cz);
        let chunk_arc = match opt_dc {
            Some(dc) => disk_to_pooled_chunk(dc, &sec_pool).map(Arc::new),
            None => out.baselines.get(&key).map(|b| Arc::clone(&b.chunk)),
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
