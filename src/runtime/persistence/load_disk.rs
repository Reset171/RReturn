use super::super::Dim;
use super::disk_schema::*;
use super::policy::*;
use super::rrbin::*;
use super::snapshots::*;
use super::storage::*;
use super::types::*;
use horizon_client::{
    advancements::Progress,
    cooldowns::Cooldowns,
    effects::{PlayerEffects, SavedEffect},
    recipe_book::Settings as RecipeBookSettings,
    save::{item_from_nbt, read_dat, Level},
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    worldborder::WorldBorder,
};
use horizon_core::{geometry::Vec3, position::BlockPos};
use horizon_world::{ground_support::GroundState, nbt::Tag};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
    sync::Arc,
};

pub fn load_commit_from_disk(world_root: &Path, commit_id: &str) -> Option<TimelineSnapshot> {
    if commit_id.trim().is_empty() || !ensure_commit_tree_ready(world_root, commit_id) {
        return None;
    }
    let cp_dir = commit_cp_dir(world_root, commit_id);
    let core: DiskCoreMeta = read_rrsn_core(&cp_dir.join("checkpoint.rrsn"))?;

    let anchor_ids: HashSet<u128> = core.anchor_ids.into_iter().collect();
    let region_files: HashSet<_> = core
        .region_files
        .into_iter()
        .map(|s| world_root.join(s))
        .collect();

    let mut offline_player_data = HashMap::new();
    let cp_players = cp_dir.join("players");
    collect_files_recursive(
        &cp_players,
        &mut offline_player_data,
        &world_root.join("players"),
        Path::new(""),
    );

    let mut guests = HashMap::with_capacity(core.guests.len());
    for g in core.guests {
        if g.uuid == 0 {
            continue;
        }
        let player_dat_hex = cp_players.join("data").join(format!("{:032x}.dat", g.uuid));
        let player_dat_std = cp_players
            .join("data")
            .join(format!("{}.dat", format_uuid_std(g.uuid)));
        let player_dat = if player_dat_hex.is_file() {
            player_dat_hex
        } else {
            player_dat_std
        };
        let player_tag = read_dat(&player_dat);

        let saved_fx: Vec<SavedEffect> = g.effects.iter().map(DiskSavedEffect::to_live).collect();
        let decoded_effects = PlayerEffects::from_saved(&saved_fx).list;

        let decoded_adv = if !g.advancements.is_empty() {
            Progress {
                criteria: g.advancements,
                memo: None,
            }
        } else {
            let adv_path = cp_players
                .join("advancements")
                .join(format!("{}.json", format_uuid_std(g.uuid)));
            fs::read_to_string(adv_path)
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .map(|v| Progress::from_json(&v))
                .unwrap_or_default()
        };

        let mut decoded_cooldowns = Cooldowns::default();
        for (group, ticks) in g.cooldowns {
            if ticks > 0 {
                decoded_cooldowns.add(Arc::from(group.as_str()), ticks);
            }
        }

        let ground = GroundState {
            on_ground: g.on_ground,
            horizontal_collision: g.ground_horizontal_collision,
            on_ground_no_blocks: g.ground_no_blocks,
            supporting_block: g.supporting_block.map(|p| BlockPos::new(p[0], p[1], p[2])),
        };

        let guest_attachments = match horizon_mod_runtime::attachments::attachment_compound(
            player_tag
                .as_ref()
                .and_then(|tag| tag.get(horizon_mod_runtime::attachments::ATTACHMENTS_KEY)),
        ) {
            Ok(Some(data)) => {
                let mut a = horizon_mod_runtime::attachments::ResidentAttachments::default();
                *a = horizon_mod_runtime::attachments::Attachments::from_nbt(data.clone());
                a
            }
            _ => horizon_mod_runtime::attachments::ResidentAttachments::default(),
        };

        let mut inventory = vec![None; 36];
        let inv_decoded = items_from_raw_nbt(&g.inventory);
        let has_meta_inv = !g.inventory.is_empty();
        for (dst, src) in inventory.iter_mut().zip(inv_decoded.into_iter()) {
            *dst = src;
        }
        let armor = [
            item_from_raw_nbt(&g.armor[0]),
            item_from_raw_nbt(&g.armor[1]),
            item_from_raw_nbt(&g.armor[2]),
            item_from_raw_nbt(&g.armor[3]),
        ];
        let craft_grid = [
            item_from_raw_nbt(&g.craft_grid[0]),
            item_from_raw_nbt(&g.craft_grid[1]),
            item_from_raw_nbt(&g.craft_grid[2]),
            item_from_raw_nbt(&g.craft_grid[3]),
        ];
        let mut ender_items = vec![None; 27];
        let ender_decoded = items_from_raw_nbt(&g.ender_items);
        let has_meta_ender = !g.ender_items.is_empty();
        for (dst, src) in ender_items.iter_mut().zip(ender_decoded.into_iter()) {
            *dst = src;
        }

        let mut guest_snap = GuestSnapshot {
            uuid: g.uuid,
            dimension: g.dimension,
            position: g.position,
            velocity: Vec3::new(g.velocity[0], g.velocity[1], g.velocity[2]),
            yaw: g.yaw,
            pitch: g.pitch,
            head_yaw: g.head_yaw,
            on_ground: g.on_ground,
            ground,
            game_mode: g.game_mode,
            previous_game_mode: g.previous_game_mode,
            flying: g.flying,
            flying_speed: if g.flying_speed.is_finite() {
                g.flying_speed
            } else {
                0.05
            },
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
            spawn: None,
            respawn_elsewhere: None,
            last_death: None,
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
            inventory,
            armor,
            offhand: item_from_raw_nbt(&g.offhand),
            carried: item_from_raw_nbt(&g.carried),
            ender_items,
            selected: g.selected as usize,
            craft_grid,
            craft_result: item_from_raw_nbt(&g.craft_result),
            effects: decoded_effects,
            effects_tick_count: g.effects_tick_count,
            effects_changes: g.effects_changes,
            shield_cooldown: g.shield_cooldown,
            cooldowns: decoded_cooldowns,
            recipe_book: RecipeBookSettings::default(),
            advancements: decoded_adv,
            stats: g.stats,
            seen_credits: g.seen_credits,
            post_effects: g.post_effects,
            attachments: guest_attachments,
            saved: player_tag.clone(),
            hook: g.hook.map(HookSnapshot::from),
            motion: None,
            play_continuity: None,
        };

        if let Some(tag) = &player_tag {
            let mut p_level = Level::default();
            p_level.read_player(tag);
            guest_snap.spawn = p_level.spawn;
            guest_snap.respawn_elsewhere = p_level.respawn_elsewhere;
            guest_snap.last_death = p_level.last_death;
            guest_snap.recipe_book = p_level.recipe_book;

            if !has_meta_inv
                && let Some(Tag::List(items)) = tag.get("Inventory")
            {
                for it in items {
                    let slot = it
                        .get("Slot")
                        .and_then(|v| match v {
                            Tag::Byte(b) => Some(*b as i16),
                            Tag::Short(s) => Some(*s),
                            Tag::Int(i) => Some(*i as i16),
                            _ => None,
                        })
                        .unwrap_or(0);
                    if let Some(stack) = item_from_nbt(it) {
                        match slot {
                            0..=35 => guest_snap.inventory[slot as usize] = Some(stack),
                            100 => guest_snap.armor[3] = Some(stack),
                            101 => guest_snap.armor[2] = Some(stack),
                            102 => guest_snap.armor[1] = Some(stack),
                            103 => guest_snap.armor[0] = Some(stack),
                            -106 | 150 => guest_snap.offhand = Some(stack),
                            _ => {}
                        }
                    }
                }
            }
            if !has_meta_ender
                && let Some(Tag::List(ender)) = tag.get("EnderItems")
            {
                for it in ender {
                    let slot = it
                        .get("Slot")
                        .and_then(|v| match v {
                            Tag::Byte(b) => Some(*b as usize),
                            Tag::Short(s) => Some(*s as usize),
                            Tag::Int(i) => Some(*i as usize),
                            _ => None,
                        })
                        .unwrap_or(0);
                    if slot < guest_snap.ender_items.len()
                        && let Some(stack) = item_from_nbt(it)
                    {
                        guest_snap.ender_items[slot] = Some(stack);
                    }
                }
            }
        }

        guests.insert(g.uuid, guest_snap);
    }

    let disk_level = Level::read(&cp_dir);
    let globals_tag = read_dat(&cp_dir.join("rreturn_globals.dat"));
    let weather = globals_tag
        .as_ref()
        .and_then(|t| t.get("weather"))
        .and_then(|w| {
            Some(horizon_client::world::Weather {
                clear_time: match w.get("clear_time") {
                    Some(Tag::Int(v)) => *v,
                    _ => return None,
                },
                rain_time: match w.get("rain_time") {
                    Some(Tag::Int(v)) => *v,
                    _ => 0,
                },
                thunder_time: match w.get("thunder_time") {
                    Some(Tag::Int(v)) => *v,
                    _ => 0,
                },
                raining: matches!(w.get("raining"), Some(Tag::Byte(b)) if *b != 0),
                thundering: matches!(w.get("thundering"), Some(Tag::Byte(b)) if *b != 0),
                rain_level: (
                    match w.get("rain_lvl0") {
                        Some(Tag::Float(v)) => f32::from_bits(*v),
                        _ => 0.0,
                    },
                    match w.get("rain_lvl1") {
                        Some(Tag::Float(v)) => f32::from_bits(*v),
                        _ => 0.0,
                    },
                ),
                thunder_level: (
                    match w.get("thunder_lvl0") {
                        Some(Tag::Float(v)) => f32::from_bits(*v),
                        _ => 0.0,
                    },
                    match w.get("thunder_lvl1") {
                        Some(Tag::Float(v)) => f32::from_bits(*v),
                        _ => 0.0,
                    },
                ),
            })
        })
        .unwrap_or_else(|| disk_level.as_ref().map(|l| l.weather).unwrap_or_default());
    let enabled_features = disk_level
        .as_ref()
        .map(|l| &l.enabled_features[..])
        .unwrap_or(&[]);
    let rules = Arc::new(horizon_client::gamerules::GameRules::load_with_features(
        &cp_dir,
        enabled_features,
    ));
    let dragon_fight_dat = fs::read(fight_dat_path(&cp_dir)).ok();
    let trader_dat = fs::read(trader_dat_path(&cp_dir)).ok();

    let trader_tag = globals_tag
        .as_ref()
        .and_then(|t| t.get("trader_tag"))
        .cloned();
    let command_storage = globals_tag
        .as_ref()
        .and_then(|t| match t.get("command_storage") {
            Some(Tag::Compound(map)) => {
                let mut cs = horizon_client::command_storage::CommandStorage::default();
                for (k, v) in map {
                    cs.set_unsaved(&k.to_string_lossy(), v.clone());
                }
                Some(Arc::new(cs))
            }
            _ => None,
        });
    let stopwatches_elapsed = globals_tag.as_ref().and_then(|t| {
        match t.get("stopwatches_elapsed") {
            Some(Tag::Compound(map)) => {
                let mut out = BTreeMap::new();
                for (k, v) in map {
                    if let Tag::Long(ms) = v {
                        out.insert(k.to_string_lossy(), *ms);
                    }
                }
                Some(out)
            }
            _ => None,
        }
    });
    let rand_sequences = globals_tag
        .as_ref()
        .and_then(|t| t.get("rand_sequences"))
        .map(horizon_client::random_sequences::RandomSequences::from_nbt)
        .or_else(|| {
            read_dat(&cp_dir.join("data/minecraft/random_sequences.dat"))
                .and_then(|t| t.get("data").cloned())
                .map(|d| horizon_client::random_sequences::RandomSequences::from_nbt(&d))
        })
        .unwrap_or_default();
    let border = globals_tag
        .as_ref()
        .and_then(|t| t.get("border"))
        .map(WorldBorder::unpack)
        .or_else(|| {
            read_dat(&cp_dir.join("dimensions/minecraft/overworld/data/minecraft/world_border.dat"))
                .or_else(|| read_dat(&cp_dir.join("data/minecraft/world_border.dat")))
                .and_then(|t| t.get("data").map(WorldBorder::unpack))
        })
        .unwrap_or_default();

    let scoreboard = globals_tag
        .as_ref()
        .and_then(|t| t.get("scoreboard"))
        .map(Scoreboard::unpack)
        .or_else(|| {
            read_dat(&cp_dir.join("data/minecraft/scoreboard.dat"))
                .and_then(|t| t.get("data").map(Scoreboard::unpack))
        })
        .unwrap_or_default();

    let bossbars = globals_tag
        .as_ref()
        .and_then(|t| t.get("bossbars").cloned())
        .unwrap_or_else(|| Tag::Compound(Default::default()));

    let sculk_tracker = globals_tag
        .as_ref()
        .and_then(|t| t.get("sculk_tracker"))
        .map(WardenSpawnTracker::from_nbt)
        .unwrap_or_default();

    let fight_tag = globals_tag
        .as_ref()
        .and_then(|t| t.get("fight_state").cloned());

    let player_extra = globals_tag
        .as_ref()
        .and_then(|t| t.get("player_extra").cloned())
        .or_else(|| disk_level.as_ref().and_then(|l| l.player_extra.clone()));

    let player_attachments = globals_tag
        .as_ref()
        .and_then(|t| match t.get("player_attachments") {
            Some(Tag::Compound(c)) => {
                let mut a = horizon_mod_runtime::attachments::ResidentAttachments::default();
                *a = horizon_mod_runtime::attachments::Attachments::from_nbt(c.clone());
                Some(a)
            }
            _ => None,
        })
        .unwrap_or_default();

    let mut guest_attachments = HashMap::new();
    if let Some(Tag::List(list)) = globals_tag.as_ref().and_then(|t| t.get("guest_attachments")) {
        for item in list {
            if let (Some(Tag::String(u_str)), Some(Tag::Compound(c))) =
                (item.get("uuid"), item.get("data"))
                && let Ok(s) = u_str.to_string()
                && let Ok(u) = u128::from_str_radix(&s, 16)
            {
                guest_attachments.insert(
                    u,
                    horizon_mod_runtime::attachments::Attachments::from_nbt(c.clone()),
                );
            }
        }
    }

    let mut entity_attachments = FxHashMap::default();
    if let Some(Tag::List(list)) = globals_tag
        .as_ref()
        .and_then(|t| t.get("entity_attachments"))
    {
        for item in list {
            if let (Some(Tag::Int(id)), Some(Tag::Compound(c))) =
                (item.get("id"), item.get("data"))
            {
                entity_attachments.insert(
                    *id as u32,
                    horizon_mod_runtime::attachments::Attachments::from_nbt(c.clone()),
                );
            }
        }
    }

    let mut command_clocks = BTreeMap::new();
    for (k, ticks, partial, rate, paused) in core.command_clocks {
        command_clocks.insert(
            k,
            (
                ticks,
                super::super::chat::WorldClock {
                    partial,
                    rate,
                    paused,
                },
            ),
        );
    }

    let mut portals_entities = HashMap::with_capacity(core.portals_entities.len());
    for (id, cd) in core.portals_entities {
        let mut st = horizon_client::nether_portal::PortalState::default();
        st.cooldown = cd;
        portals_entities.insert(id, st);
    }

    let mut mob_players = horizon_client::fast_hash::FxHashMap::default();
    for (k, v) in core.mob_players {
        mob_players.insert(k, v);
    }

    let custom_states = decode_custom_states_tag(
        globals_tag.as_ref().and_then(|t| t.get("custom_states")),
    );

    Some(TimelineSnapshot {
        anchor_ids,
        policy: RollbackPolicy::from(core.policy),
        game_time: core.game_time,
        day_time: core.day_time,
        weather,
        health_rules: core.health_rules.to_live(core.difficulty),
        rules,
        border,
        bossbars,
        sculk_tracker,
        sculk_darkness: core.sculk_darkness,
        dragon_fight_dat,
        fight_tag,
        trader_dat,
        trader_tag,
        rand_sequences: Arc::new(rand_sequences),
        region_files,
        difficulty: core.difficulty,
        difficulty_locked: core.difficulty_locked,
        clock_rate: core.clock_rate,
        clock_frozen: core.clock_frozen,
        time_rate: core.time_rate,
        time_partial: core.time_partial,
        time_paused: core.time_paused,
        command_clocks,
        world_spawn: core.world_spawn,
        world_spawn_angle: core.world_spawn_angle,
        next_entity: core.next_entity,
        ticked_entities_through: core.ticked_entities_through,
        ordered_state: OrderedStateSnapshot {
            announced: horizon_client::join_seq::JoinSeq::upcoming(),
            ..Default::default()
        },
        cat_tick: core.cat_tick,
        phantom_tick: core.phantom_tick,
        patrol_next_tick: core.patrol_next_tick,
        trader_tick_delay: core.trader_tick_delay.clamp(1, 1200),
        trader_dirty: core.trader_dirty,
        village_siege: VillageSiegeSnapshot {
            tonight: core.village_siege.tonight,
            set_up: core.village_siege.set_up,
            zombies_to_spawn: core.village_siege.zombies_to_spawn,
            next_spawn_time: core.village_siege.next_spawn_time,
            spot: core.village_siege.spot,
        },
        player_extra,
        shoulder_time: core.shoulder_time.into_iter().collect(),
        fangs: Arc::new(Default::default()),
        ominous_spawners: Vec::new(),
        portals_entities,
        end_gateway_cooldowns: core.end_gateways.into_iter().collect(),
        lectern_pulses: core
            .lectern_pulses
            .into_iter()
            .map(|(p, t)| ((p[0], p[1], p[2]), t))
            .collect(),
        player_beds: core
            .player_beds
            .into_iter()
            .map(|(d, p)| (Dim::from_id(&d), p))
            .collect(),
        sleep_seen: core.sleep_seen,
        lead_killers: core
            .lead_killers
            .into_iter()
            .map(|(id, u, d)| (id, (u, Dim::from_id(&d))))
            .collect(),
        lid_openers: core
            .lid_openers
            .into_iter()
            .map(|(p, c)| ((p[0], p[1], p[2]), c))
            .collect(),
        entity_attachments,
        player_attachments,
        guest_attachments,
        scheduled_events: core
            .scheduled_events
            .into_iter()
            .map(|(id, time, seq)| Scheduled { id, time, seq })
            .collect(),
        scoreboard: Arc::new(scoreboard),
        command_storage,
        stopwatches_elapsed,
        sound_seed_state: core.sound_seed_state,
        det_rng_uniquifier: core.det_rng_uniquifier,
        tnt_seq: Arc::new(core.tnt_seq),
        cmd_post_effects: core.cmd_post_effects,
        guests,
        offline_player_data: Arc::new(offline_player_data),
        levels: HashMap::new(),
        mob_players,
        disk_restored: false,
        disk_unload_epoch: 0,
        disk_mutation_epoch: 0,
        client_using: None,
        client_use_duration: 0,
        client_use_ticks_set: false,
        client_crossbow_sounds: [false; 2],
        custom_states,
    })
}

pub fn load_slot_from_disk(world_root: &Path, commit_or_ref: &str) -> Option<TimelineSnapshot> {
    let cid = rr_vcs::resolve_commit_id(world_root, commit_or_ref).ok()?;
    load_commit_from_disk(world_root, &cid)
}