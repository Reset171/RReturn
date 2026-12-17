use super::super::Dim;
use super::disk_schema::*;
use super::rrbin::*;
use super::snapshots::*;
use super::storage::*;
use super::types::*;
use horizon_client::{
    effects::PlayerEffects,
    save::write_dat,
};
use horizon_core::ticks::ChunkTicks;
use horizon_world::nbt::Tag;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
};

pub fn encode_chunk_ticks_entry(
    cx: i32,
    cz: i32,
    ct: &ChunkTicks,
    game_time: i64,
) -> Option<DiskChunkTicksEntry> {
    if ct.count() == 0 {
        return None;
    }
    let pending_len = ct.count().saturating_sub(ct.queued().len());
    let pending: Vec<DiskSavedTick> = if pending_len > 0 {
        ct.pack(game_time)
            .into_iter()
            .take(pending_len)
            .map(|s| DiskSavedTick {
                kind: s.kind.0,
                pos: [s.pos.x, s.pos.y, s.pos.z],
                delay: s.delay,
                priority: s.priority as i8,
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut ticks = ct.queued().to_vec();
    ticks.sort_by_key(|t| (t.trigger_tick, t.priority as i8, t.sub_tick_order));
    let queued: Vec<DiskQueuedTick> = ticks
        .into_iter()
        .map(|t| DiskQueuedTick {
            kind: t.kind.0,
            pos: [t.pos.x, t.pos.y, t.pos.z],
            trigger_tick: t.trigger_tick,
            priority: t.priority as i8,
            sub_tick_order: t.sub_tick_order,
        })
        .collect();
    Some(DiskChunkTicksEntry {
        cx,
        cz,
        pending,
        queued,
    })
}

pub fn encode_chunk_ticks_bin(
    chunk_ticks: &HashMap<(i32, i32), (ChunkTicks, ChunkTicks)>,
    fluid: bool,
    game_time: i64,
) -> Vec<DiskChunkTicksEntry> {
    let mut keys: Vec<(i32, i32)> = chunk_ticks.keys().copied().collect();
    keys.sort_unstable();
    let mut out = Vec::new();
    for (cx, cz) in keys {
        let Some((bt, ft)) = chunk_ticks.get(&(cx, cz)) else {
            continue;
        };
        let ct = if fluid { ft } else { bt };
        if let Some(entry) = encode_chunk_ticks_entry(cx, cz, ct, game_time) {
            out.push(entry);
        }
    }
    out
}

pub fn build_disk_core_meta(
    world_root: &Path,
    slot: &str,
    saved_at_unix: u64,
    snap: &TimelineSnapshot,
) -> DiskCoreMeta {
    let mut guests = Vec::with_capacity(snap.guests.len());
    for g in snap.guests.values() {
        let fx_holder = PlayerEffects {
            list: g.effects.clone(),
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
        guests.push(DiskGuestMeta {
            uuid: g.uuid,
            dimension: g.dimension.as_str().to_owned(),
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
                item_to_raw_nbt(&g.armor[0]),
                item_to_raw_nbt(&g.armor[1]),
                item_to_raw_nbt(&g.armor[2]),
                item_to_raw_nbt(&g.armor[3]),
            ],
            offhand: item_to_raw_nbt(&g.offhand),
            carried: item_to_raw_nbt(&g.carried),
            craft_grid: [
                item_to_raw_nbt(&g.craft_grid[0]),
                item_to_raw_nbt(&g.craft_grid[1]),
                item_to_raw_nbt(&g.craft_grid[2]),
                item_to_raw_nbt(&g.craft_grid[3]),
            ],
            craft_result: item_to_raw_nbt(&g.craft_result),
            ender_items: items_to_raw_nbt(&g.ender_items),
            shield_cooldown: g.shield_cooldown,
            cooldowns,
            seen_credits: g.seen_credits,
            post_effects: g.post_effects.clone(),
            effects,
            effects_tick_count: g.effects_tick_count,
            effects_changes: g.effects_changes,
            advancements: g.advancements.criteria.clone(),
            stats: g.stats.clone(),
            hook: g.hook.as_ref().map(DiskHookMeta::from),
        });
    }

    DiskCoreMeta {
        slot: slot.to_owned(),
        saved_at_unix,
        game_time: snap.game_time,
        day_time: snap.day_time,
        difficulty: snap.difficulty,
        difficulty_locked: snap.difficulty_locked,
        clock_rate: snap.clock_rate,
        clock_frozen: snap.clock_frozen,
        time_rate: snap.time_rate,
        time_partial: snap.time_partial,
        time_paused: snap.time_paused,
        command_clocks: snap
            .command_clocks
            .iter()
            .map(|(k, (ticks, c))| (k.clone(), *ticks, c.partial, c.rate, c.paused))
            .collect(),
        world_spawn: snap.world_spawn,
        world_spawn_angle: snap.world_spawn_angle,
        next_entity: snap.next_entity,
        ticked_entities_through: snap.ticked_entities_through,
        cat_tick: snap.cat_tick,
        phantom_tick: snap.phantom_tick,
        patrol_next_tick: snap.patrol_next_tick,
        trader_tick_delay: snap.trader_tick_delay,
        trader_dirty: snap.trader_dirty,
        village_siege: DiskVillageSiege {
            tonight: snap.village_siege.tonight,
            set_up: snap.village_siege.set_up,
            zombies_to_spawn: snap.village_siege.zombies_to_spawn,
            next_spawn_time: snap.village_siege.next_spawn_time,
            spot: snap.village_siege.spot,
        },
        shoulder_time: snap.shoulder_time.iter().map(|(&k, &v)| (k, v)).collect(),
        portals_entities: snap
            .portals_entities
            .iter()
            .map(|(&id, st)| (id, st.cooldown))
            .collect(),
        end_gateways: snap
            .end_gateway_cooldowns
            .iter()
            .map(|(&id, &cd)| (id, cd))
            .collect(),
        lectern_pulses: snap
            .lectern_pulses
            .iter()
            .map(|&((x, y, z), t)| ([x, y, z], t))
            .collect(),
        player_beds: snap
            .player_beds
            .iter()
            .map(|&(dim, pos)| (dim.id().to_owned(), pos))
            .collect(),
        lid_openers: snap
            .lid_openers
            .iter()
            .map(|(&(x, y, z), &c)| ([x, y, z], c))
            .collect(),
        scheduled_events: snap
            .scheduled_events
            .iter()
            .map(|s| (s.id.clone(), s.time, s.seq))
            .collect(),
        sleep_seen: snap.sleep_seen,
        sound_seed_state: snap.sound_seed_state,
        det_rng_uniquifier: snap.det_rng_uniquifier,
        tnt_seq: (*snap.tnt_seq).clone(),
        cmd_post_effects: snap.cmd_post_effects.clone(),
        sculk_darkness: snap.sculk_darkness,
        health_rules: DiskHealthRules::from_live(snap.health_rules),
        policy: DiskPolicy::from(snap.policy),
        anchor_ids: snap.anchor_ids.iter().copied().collect(),
        region_files: snap
            .region_files
            .iter()
            .filter_map(|p| {
                p.strip_prefix(world_root)
                    .ok()
                    .map(|rel| rel.to_string_lossy().to_string())
            })
            .collect(),
        lead_killers: snap
            .lead_killers
            .iter()
            .map(|(&id, &(u, dim))| (id, u, dim.id().to_owned()))
            .collect(),
        mob_players: snap.mob_players.iter().map(|(&k, &v)| (k, v)).collect(),
        guests,
    }
}

pub fn build_disk_levels_meta(snap: &TimelineSnapshot) -> DiskLevelsMeta {
    let mut levels = Vec::with_capacity(snap.levels.len());
    for (&dim, lsnap) in &snap.levels {
        let mut loaded_chunks: Vec<(i32, i32)> = lsnap.chunks.keys().copied().collect();
        loaded_chunks.sort_unstable();
        let mut inhabited_keys: Vec<(i32, i32)> = lsnap.inhabited.keys().copied().collect();
        inhabited_keys.sort_unstable();
        let inhabited = inhabited_keys
            .into_iter()
            .filter_map(|k| lsnap.inhabited.get(&k).map(|&v| (k, v)))
            .collect();
        let raid_runtime = DiskRaidRuntime {
            present: lsnap.raid_runtime.present,
            loaded: lsnap.raid_runtime.loaded,
            omen_loaded: lsnap.raid_runtime.omen_loaded,
            omen_position: lsnap.raid_runtime.omen_position,
            unseeded: lsnap
                .raid_runtime
                .unseeded
                .as_ref()
                .map(|v| v.iter().map(|&(id, p)| (id, p as u32)).collect()),
            bar_hurts: lsnap.raid_runtime.bar_hurts.clone(),
            homes: lsnap
                .raid_runtime
                .homes
                .iter()
                .map(|(id, at, beds)| (*id, *at, (**beds).clone()))
                .collect(),
        };
        levels.push(DiskLevelMeta {
            dim_id: dim.id().to_owned(),
            loaded_chunks,
            level_rng: lsnap.random.state(),
            level_rng_gaussian: lsnap.random.cached_gaussian().map(f64::to_bits),
            random_tick_value: lsnap.random_tick_value,
            end_clock: lsnap.end_clock,
            comparator_outputs: lsnap
                .comparator_outputs
                .iter()
                .map(|(p, &o)| ([p.x, p.y, p.z], o))
                .collect(),
            torch_toggles: lsnap
                .torch_toggles
                .iter()
                .map(|&(p, t)| ([p.x, p.y, p.z], t))
                .collect(),
            moving_pistons: lsnap
                .moving_pistons
                .iter()
                .map(|(p, mp)| ([p.x, p.y, p.z], DiskMovingPiston::from_live(mp)))
                .collect(),
            piston_pushes: lsnap
                .piston_pushes
                .iter()
                .map(|(p, mp, np)| ([p.x, p.y, p.z], DiskMovingPiston::from_live(mp), *np))
                .collect(),
            block_events: lsnap
                .block_events
                .iter()
                .map(|e| ([e.pos.x, e.pos.y, e.pos.z], e.block.0, e.param_a, e.param_b))
                .collect(),
            chest_openers: lsnap
                .chest_openers
                .iter()
                .map(|&((x, y, z), (count, range))| ([x, y, z], count, range.to_bits()))
                .collect(),
            lid_openers: lsnap
                .lid_openers
                .iter()
                .map(|(&(x, y, z), &c)| ([x, y, z], c))
                .collect(),
            lectern_pulses: lsnap
                .lectern_pulses
                .iter()
                .map(|&((x, y, z), t)| ([x, y, z], t))
                .collect(),
            gateway_anims: lsnap
                .gateway_anims
                .iter()
                .map(|&(pos, gw)| (pos, gw.age, gw.teleport_cooldown))
                .collect(),
            hoppers: lsnap
                .hoppers
                .iter()
                .map(|(&(x, y, z), h)| ([x, y, z], h.cooldown))
                .collect(),
            chunk_block_ticks: encode_chunk_ticks_bin(&lsnap.chunk_ticks, false, snap.game_time),
            chunk_fluid_ticks: encode_chunk_ticks_bin(&lsnap.chunk_ticks, true, snap.game_time),
            inhabited,
            be_ticker_order: lsnap
                .block_entity_ticker_order
                .iter()
                .map(|&(x, y, z)| [x, y, z])
                .collect(),
            be_asleep: lsnap
                .block_entity_asleep
                .iter()
                .map(|&(x, y, z)| [x, y, z])
                .collect(),
            raid_runtime,
            last_hurt_by_player: lsnap
                .last_hurt_by_player
                .iter()
                .map(|(&k, v)| (k, v.0))
                .collect(),
            love_cause: lsnap.love_cause.iter().map(|(&k, &v)| (k, v)).collect(),
            died: lsnap.died.iter().copied().collect(),
            persist_uuids: lsnap.persist_uuids.iter().map(|(&id, &u)| (id, u)).collect(),
            mob_runtime: lsnap
                .mobs
                .iter()
                .map(|m| DiskMobRtEntry {
                    id: m.id,
                    age: m.age,
                    invulnerable: m.invulnerable,
                    last_hurt_bits: m.last_hurt.to_bits(),
                    swell: m.swell,
                    previous_swell: m.previous_swell,
                    ambient_timer: m.ambient_timer,
                    rng_state: m.random.state(),
                    rng_gaussian_bits: m.random.cached_gaussian().map(f64::to_bits),
                    anger: m.extra.anger,
                    anger_end: m.extra.anger_end,
                    anger_stamp: m.extra.anger_stamp,
                    counter: m.extra.counter,
                    counter2: m.extra.counter2,
                    anim_ticks: m.extra.anim_ticks,
                    egg_time: m.extra.egg_time,
                    flag: m.extra.flag,
                    flag2: m.extra.flag2,
                    vector_bits: [
                        m.extra.vector[0].to_bits(),
                        m.extra.vector[1].to_bits(),
                        m.extra.vector[2].to_bits(),
                    ],
                    ints: m.extra.ints,
                    body_adopted: m.extra.adopted_body.is_some(),
                    extra: Some(DiskMobExtra::from_mob(m)),
                })
                .collect(),
            item_runtime: lsnap
                .dropped
                .iter()
                .map(|d| DiskItemRtEntry {
                    id: d.id,
                    ticks: d.ticks,
                    bob_offset_bits: d.bob_offset.to_bits(),
                    rng_state: d.random.state(),
                    rng_gaussian_bits: d.random.cached_gaussian().map(f64::to_bits),
                    extra: Some(DiskItemExtra::from_item(d)),
                })
                .collect(),
            orb_runtime: lsnap.orbs.iter().map(|o| (o.id, o.ticks)).collect(),
            portals_entities: lsnap
                .portals_entities
                .iter()
                .map(|(&id, st)| (id, st.cooldown))
                .collect(),
            tnts: lsnap
                .tnts
                .iter()
                .map(|t| DiskTntEntry {
                    id: t.id,
                    pos: [t.position.x, t.position.y, t.position.z],
                    vel: [t.velocity.x, t.velocity.y, t.velocity.z],
                    fuse: t.fuse,
                    power: t.power,
                    no_gravity: t.no_gravity,
                    on_ground: t.on_ground,
                    fall_distance: t.fall_distance,
                    rot: t.rotation,
                })
                .collect(),
            falling: lsnap
                .falling
                .iter()
                .map(|f| DiskFallingEntry {
                    id: f.id,
                    state: f.state.0,
                    pos: [f.position.x, f.position.y, f.position.z],
                    vel: [f.velocity.x, f.velocity.y, f.velocity.z],
                    age: f.age,
                    no_gravity: f.no_gravity,
                    drop_item: f.drop_item,
                    on_ground: f.on_ground,
                    fall_distance: f.fall_distance,
                    rot: f.rotation,
                })
                .collect(),
            boat_velocities: lsnap
                .boats
                .iter()
                .map(|b| (b.id, [b.velocity.x, b.velocity.y, b.velocity.z]))
                .collect(),
            cart_velocities: lsnap
                .carts
                .iter()
                .map(|c| (c.id, [c.velocity.x, c.velocity.y, c.velocity.z]))
                .collect(),
            projectiles: lsnap
                .projectiles
                .iter()
                .map(|p| DiskProjectileEntry {
                    id: p.id,
                    kind: p.kind.id().to_owned(),
                    pos: [p.position.x, p.position.y, p.position.z],
                    vel: [p.velocity.x, p.velocity.y, p.velocity.z],
                    yaw: p.yaw,
                    pitch: p.pitch,
                    age: p.age,
                    stuck: p.stuck,
                })
                .collect(),
        });
    }
    DiskLevelsMeta { levels }
}

pub fn save_slot_to_disk(world_root: &Path, slot: &str, snap: &TimelineSnapshot) -> bool {
    save_slot_to_disk_with_facts(world_root, slot, snap, None)
}

pub fn build_rreturn_globals_tag(
    snap: &TimelineSnapshot,
    facts: Option<&horizon_client::blocks::BlockFacts>,
) -> Tag {
    let guest_att_list: Vec<Tag> = snap
        .guest_attachments
        .iter()
        .map(|(&u, att)| {
            Tag::compound([
                ("uuid", Tag::String((&format!("{:032x}", u)[..]).into())),
                ("data", Tag::Compound(att.to_nbt())),
            ])
        })
        .collect();
    let entity_att_list: Vec<Tag> = snap
        .entity_attachments
        .iter()
        .map(|(&id, att)| {
            Tag::compound([
                ("id", Tag::Int(id as i32)),
                ("data", Tag::Compound(att.to_nbt())),
            ])
        })
        .collect();
    let mut globals_entries = vec![
        ("border", snap.border.pack()),
        ("scoreboard", snap.scoreboard.pack()),
        ("bossbars", snap.bossbars.clone()),
        ("sculk_tracker", snap.sculk_tracker.to_nbt()),
        ("rand_sequences", snap.rand_sequences.to_nbt()),
        (
            "player_attachments",
            Tag::Compound(snap.player_attachments.to_nbt()),
        ),
        ("guest_attachments", Tag::List(guest_att_list)),
        ("entity_attachments", Tag::List(entity_att_list)),
        (
            "weather",
            Tag::compound([
                ("clear_time", Tag::Int(snap.weather.clear_time)),
                ("rain_time", Tag::Int(snap.weather.rain_time)),
                ("thunder_time", Tag::Int(snap.weather.thunder_time)),
                ("raining", Tag::Byte(i8::from(snap.weather.raining))),
                ("thundering", Tag::Byte(i8::from(snap.weather.thundering))),
                ("rain_lvl0", Tag::Float(snap.weather.rain_level.0.to_bits())),
                ("rain_lvl1", Tag::Float(snap.weather.rain_level.1.to_bits())),
                ("thunder_lvl0", Tag::Float(snap.weather.thunder_level.0.to_bits())),
                ("thunder_lvl1", Tag::Float(snap.weather.thunder_level.1.to_bits())),
            ]),
        ),
    ];
    for (dim, border_key, be_key) in [
        (Dim::Overworld, "border_overworld", "block_entities_overworld"),
        (Dim::Nether, "border_nether", "block_entities_nether"),
        (Dim::End, "border_end", "block_entities_end"),
    ] {
        if let Some(ls) = snap.levels.get(&dim) {
            globals_entries.push((border_key, ls.border.pack()));
            if let Some(facts) = facts {
                let mut be_pos: Vec<(i32, i32, i32)> =
                    ls.block_entities.keys().copied().collect();
                be_pos.sort_unstable();
                let encoded: Vec<Tag> = be_pos
                    .into_iter()
                    .filter(|p| p.1 != horizon_gameplay::minecarts::CART_KEY_Y)
                    .filter_map(|p| {
                        let be = ls.block_entities.get(&p)?;
                        let bname = ls
                            .chunks
                            .get(&(p.0 >> 4, p.2 >> 4))
                            .map(|c| {
                                facts.get(c.block(p.0 & 15, p.1, p.2 & 15)).name.as_ref()
                            })
                            .unwrap_or("minecraft:stone");
                        Some(horizon_client::save::block_entity_encode::encode(
                            p, be, bname,
                        ))
                    })
                    .collect();
                globals_entries.push((be_key, Tag::List(encoded)));
            }
        }
    }
    if let Some(ft) = &snap.fight_tag {
        globals_entries.push(("fight_state", ft.clone()));
    }
    if let Some(tt) = &snap.trader_tag {
        globals_entries.push(("trader_tag", tt.clone()));
    }
    if let Some(pe) = &snap.player_extra {
        globals_entries.push(("player_extra", pe.clone()));
    }
    if let Some(cs) = &snap.command_storage {
        let keys = cs.keys();
        if !keys.is_empty() {
            let entries: Vec<(&str, Tag)> = keys.iter().map(|k| (k.as_str(), cs.get(k))).collect();
            globals_entries.push(("command_storage", Tag::compound(entries)));
        }
    }
    if let Some(sw) = &snap.stopwatches_elapsed
        && !sw.is_empty()
    {
        let entries: Vec<(&str, Tag)> = sw.iter().map(|(k, &v)| (k.as_str(), Tag::Long(v))).collect();
        globals_entries.push(("stopwatches_elapsed", Tag::compound(entries)));
    }
    if let Some(cs) = &snap.custom_states
        && !cs.is_empty()
    {
        globals_entries.push(("custom_states", encode_custom_states_tag(cs)));
    }
    Tag::compound(globals_entries)
}

pub fn ingest_world_dir_recursive(
    world_root: &Path,
    dir: &Path,
    rel_prefix: &str,
    stat_cache: &mut HashMap<String, (u64, i128, String)>,
    blobs: &mut BTreeMap<String, String>,
) -> std::io::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let rel = format!("{rel_prefix}/{name}");
        if p.is_dir() {
            ingest_world_dir_recursive(world_root, &p, &rel, stat_cache, blobs)?;
        } else if p.is_file() {
            let sha = rr_vcs::ingest_file_to_store(world_root, &p, &rel, stat_cache)?;
            blobs.insert(rel, sha);
        }
    }
    Ok(())
}

pub fn ingest_live_world_files_to_blobs(
    world_root: &Path,
    stat_cache: &mut HashMap<String, (u64, i128, String)>,
) -> std::io::Result<BTreeMap<String, String>> {
    let level_dat = world_root.join("level.dat");
    if !level_dat.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "level.dat missing",
        ));
    }
    let mut blobs = BTreeMap::new();
    let lvl_sha = rr_vcs::ingest_file_to_store(world_root, &level_dat, "level.dat", stat_cache)?;
    blobs.insert("level.dat".to_owned(), lvl_sha);
    for dir_name in ["players", "data", "dimensions", "generated"] {
        ingest_world_dir_recursive(
            world_root,
            &world_root.join(dir_name),
            dir_name,
            stat_cache,
            &mut blobs,
        )?;
    }
    Ok(blobs)
}

pub fn save_commit_to_disk_with_facts(
    world_root: &Path,
    mut record: rr_vcs::CommitRecord,
    snap: &TimelineSnapshot,
    facts: Option<&horizon_client::blocks::BlockFacts>,
) -> Option<rr_vcs::CommitRecord> {
    let mut stat_cache = HashMap::new();
    let mut blobs = ingest_live_world_files_to_blobs(world_root, &mut stat_cache).ok()?;

    let stage_dir = rr_vcs::commit_dir(world_root, &record.id).join(".sync_stage");
    let _ = fs::remove_dir_all(&stage_dir);
    if fs::create_dir_all(&stage_dir).is_err() {
        return None;
    }

    let write_res = (|| -> std::io::Result<()> {
        let globals_path = stage_dir.join("rreturn_globals.dat");
        write_dat(&globals_path, build_rreturn_globals_tag(snap, facts))
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let g_bytes = fs::read(&globals_path)?;
        blobs.insert(
            "rreturn_globals.dat".to_owned(),
            rr_vcs::store_object_bytes(world_root, &g_bytes)?,
        );

        let core_meta =
            build_disk_core_meta(world_root, &record.id, record.saved_at_unix, snap);
        let levels_meta = build_disk_levels_meta(snap);
        let rrsn_path = stage_dir.join("checkpoint.rrsn");
        write_rrsn_file(
            &rrsn_path,
            snap.game_time,
            record.saved_at_unix,
            core_meta.guests.len() as u32,
            &core_meta,
            &levels_meta,
        )?;
        let rrsn_bytes = fs::read(&rrsn_path)?;
        blobs.insert(
            "checkpoint.rrsn".to_owned(),
            rr_vcs::store_object_bytes(world_root, &rrsn_bytes)?,
        );
        Ok(())
    })();

    let _ = fs::remove_dir_all(&stage_dir);
    if write_res.is_err() {
        return None;
    }
    record.blobs = blobs;
    rr_vcs::finalize_commit_record(world_root, record, true).ok()
}

pub fn save_slot_to_disk_with_facts(
    world_root: &Path,
    slot: &str,
    snap: &TimelineSnapshot,
    facts: Option<&horizon_client::blocks::BlockFacts>,
) -> bool {
    let clean = slot.trim();
    if !rr_vcs::is_valid_branch_name(clean) {
        return false;
    }
    let saved_at_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let Ok((rec, _)) = rr_vcs::prepare_new_commit_target(
        world_root,
        Some(clean),
        rr_vcs::CommitKind::Api,
        String::new(),
        snap.game_time,
        snap.day_time,
        saved_at_unix,
        snap.guests.len() as u32,
        Dim::Overworld.id(),
        BTreeMap::new(),
    ) else {
        return false;
    };
    save_commit_to_disk_with_facts(world_root, rec, snap, facts).is_some()
}