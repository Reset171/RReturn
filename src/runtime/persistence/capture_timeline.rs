use super::super::{
    Dim, Game,
};
use super::det_rng::*;
use super::det_tnt_rng::capture_tnt_seq_snapshot;
use super::disk_persist::{
    bg_disk_persist_last_ns, enqueue_pending_disk_persist_commit,
};
use super::disk_schema_entities::DiskUiSnapshot;
use super::scrub_perf::*;
use super::snapshots::*;
use super::storage::is_vcs_storage_writable;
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
use super::capture_parked::*;

pub fn create_checkpoint_on_server(game: &mut Game<'_>, requester: Option<u128>) -> bool {
    create_commit_on_server_opts(
        game,
        requester,
        None,
        rr_vcs::CommitKind::Hotkey,
        "",
        true,
        None,
    )
    .is_some()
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
                        tick_count: 0,
                        impulse: Default::default(),
                        spawn_extra_particles_on_fall: false,
                        no_gravity: false,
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
                    dimension: g.dimension.as_str().to_owned(),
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
        scheduled_events: capture_timer_queue(&game.fns.schedule),
        scoreboard: Arc::new(game.score.board.clone()),
        command_storage: Some(Arc::new(game.score.storage.clone())),
        stopwatches_elapsed: Some(snapshot_stopwatches_elapsed(&game.score.stopwatches)),
        sound_seed_state: None,
        det_rng_uniquifier: current_det_rng_uniquifier(),
        tnt_seq: capture_tnt_seq_snapshot(),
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
        custom_states: api_capture_custom_states(game, "scrub", &rr_api::SaveReason::Autosave, true),
    })
}

static RAM_COMMIT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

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
    let clean = slot.trim();
    if clean == "__bench_tmp__" && !queue_disk {
        return create_ephemeral_ram_snapshot(game, clean);
    }
    let explicit = if clean.is_empty() || clean == "default" {
        None
    } else {
        Some(clean)
    };
    create_commit_on_server_opts(
        game,
        requester,
        explicit,
        rr_vcs::CommitKind::Manual,
        "",
        queue_disk,
        None,
    )
    .is_some()
}

pub fn create_ephemeral_ram_snapshot(game: &mut Game<'_>, key: &str) -> bool {
    create_commit_internal(
        game,
        None,
        Some(key),
        rr_vcs::CommitKind::Api,
        "",
        false,
        None,
        true,
    )
    .is_some()
}

pub fn create_commit_on_server_opts(
    game: &mut Game<'_>,
    requester: Option<u128>,
    explicit_branch: Option<&str>,
    kind: rr_vcs::CommitKind,
    message: &str,
    queue_disk: bool,
    ui_disk: Option<DiskUiSnapshot>,
) -> Option<String> {
    create_commit_internal(
        game,
        requester,
        explicit_branch,
        kind,
        message,
        queue_disk,
        ui_disk,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_commit_internal(
    game: &mut Game<'_>,
    requester: Option<u128>,
    explicit_branch: Option<&str>,
    kind: rr_vcs::CommitKind,
    message: &str,
    queue_disk: bool,
    ui_disk: Option<DiskUiSnapshot>,
    ephemeral: bool,
) -> Option<String> {
    if !ephemeral
        && let Some(b) = explicit_branch
        && !rr_vcs::is_valid_branch_name(b.trim())
    {
        return None;
    }
    let target_ref_label = if let Some(b) = explicit_branch {
        b.trim().to_owned()
    } else {
        with_state(|st| st.active_ref_label())
    };
    let default_reason = match kind {
        rr_vcs::CommitKind::Hotkey => rr_api::SaveReason::Hotkey,
        rr_vcs::CommitKind::Manual => rr_api::SaveReason::SlotSave,
        rr_vcs::CommitKind::Autosave => rr_api::SaveReason::Autosave,
        rr_vcs::CommitKind::Boss => rr_api::SaveReason::BossDefeat,
        rr_vcs::CommitKind::Api => rr_api::SaveReason::Command,
    };
    let save_reason = current_save_reason(default_reason);
    let (eff_queue_disk, _silent_chat) = if ephemeral {
        (false, true)
    } else {
        match api_before_save(game, &save_reason, &target_ref_label, queue_disk, false) {
            Ok(v) => v,
            Err(_) => {
                api_after_save(
                    &save_reason,
                    &target_ref_label,
                    game.world.game_time,
                    false,
                    0,
                    0,
                    0.0,
                );
                return None;
            }
        }
    };
    if !ephemeral && eff_queue_disk && !is_vcs_storage_writable(&game.world_root) {
        api_after_save(
            &save_reason,
            &target_ref_label,
            game.world.game_time,
            false,
            0,
            0,
            0.0,
        );
        return None;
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
        scheduled_events: capture_timer_queue(&game.fns.schedule),
        scoreboard: Arc::new(game.score.board.clone()),
        command_storage: Some(Arc::new(game.score.storage.clone())),
        stopwatches_elapsed: Some(snapshot_stopwatches_elapsed(&game.score.stopwatches)),
        sound_seed_state: None,
        det_rng_uniquifier: current_det_rng_uniquifier(),
        tnt_seq: capture_tnt_seq_snapshot(),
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
        custom_states: api_capture_custom_states(game, &target_ref_label, &save_reason, false),
    });
    bench_accum(Phase::CaptureGlobals, t_globals);

    let saved_at_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let clean_branch = explicit_branch.map(str::trim);

    let (commit_id, vcs_record_opt) = if ephemeral {
        (target_ref_label.clone(), None)
    } else if eff_queue_disk {
        let Ok((rec, next_head)) = rr_vcs::prepare_new_commit_target(
            &game.world_root,
            clean_branch,
            kind,
            message.to_owned(),
            now,
            game.world.day_time,
            saved_at_unix,
            timeline.guests.len() as u32,
            game.dim.id(),
            BTreeMap::new(),
        ) else {
            api_after_save(&save_reason, &target_ref_label, now, false, 0, 0, 0.0);
            return None;
        };
        if clean_branch.is_none() {
            let cid = rec.id.clone();
            with_state_mut(|st| st.sync_head(next_head, Some(cid)));
        } else if clean_branch == Some(rr_vcs::AUTOSAVE_BRANCH) {
            with_state_mut(|st| st.has_autosave = true);
        }
        (rec.id.clone(), Some(rec))
    } else {
        let seq = RAM_COMMIT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let ram_id = format!("ram_{:08x}_{:04x}", now as u64, seq);
        if clean_branch.is_none() {
            let cur_head = with_state(|st| st.head_state.clone());
            let next_head = match cur_head {
                rr_vcs::HeadState::Detached { .. } => rr_vcs::HeadState::Detached {
                    commit: ram_id.clone(),
                },
                rr_vcs::HeadState::None => rr_vcs::HeadState::Branch {
                    branch: rr_vcs::DEFAULT_MAIN_BRANCH.to_owned(),
                },
                other => other,
            };
            let cid = ram_id.clone();
            with_state_mut(|st| st.sync_head(next_head, Some(cid)));
        } else if clean_branch == Some(rr_vcs::AUTOSAVE_BRANCH) {
            with_state_mut(|st| st.has_autosave = true);
        }
        (ram_id, None)
    };

    let t_world_state = std::time::Instant::now();
    with_state_mut(|st| {
        st.anchor_ids = anchor_set;
        if clean_branch.is_none() {
            st.has_checkpoint = true;
        }
        if !ephemeral {
            st.last_created_commit_id = Some(commit_id.clone());
            st.last_save_tick = now;
            st.current_intensity = 0.0;
            st.peak_intensity = 0.0;
            st.relax_ticks = 0;
        }
    });

    set_commit_snapshot(&commit_id, Arc::clone(&timeline));

    let t_cli = std::time::Instant::now();
    let client_snap = Arc::new(ClientBlockSnapshot {
        dim: game.dim,
        chunks: active_chunks_arc,
        changed_hint: None,
        removed_hint: None,
    });
    set_client_commit_snapshot(&commit_id, client_snap);
    let client_snap_ns = t_cli.elapsed().as_nanos().min(u64::MAX as u128) as u64;

    if !ephemeral {
        if let Ok(mut tr) = loop_tracker().write() {
            tr.on_checkpoint(game.world.game_time);
        }
        record_scrub_checkpoint_marker(game.world.game_time);
    }

    let t_queue = std::time::Instant::now();
    if !ephemeral {
        cache_shared_disk_ui_slot(
            &commit_id,
            ui_disk.as_ref().map(|d| Arc::new(d.clone())),
        );
    }
    if eff_queue_disk
        && let Some(rec) = vcs_record_opt
    {
        let trim_max = (clean_branch == Some(rr_vcs::AUTOSAVE_BRANCH))
            .then(|| with_state(|st| st.autosave_max_commits.max(0) as usize));
        enqueue_pending_disk_persist_commit(
            &game.world_root,
            rec,
            timeline,
            ui_disk,
            trim_max,
        );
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
    if !ephemeral {
        if !game.world_root.as_os_str().is_empty() {
            enqueue_commit_thumbnail(game.world_root.clone(), commit_id.clone(), false);
        }
        with_state_mut(|st| st.last_save_benchmark = Some(save_bench));
        enqueue_save_bench_log(&game.world_root, &target_ref_label, save_bench, eff_queue_disk);
        api_after_save(
            &save_reason,
            &target_ref_label,
            now,
            true,
            total_chunks,
            total_mobs,
            save_bench.total_ms,
        );
    }
    Some(commit_id)
}
