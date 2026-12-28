use super::super::{Dim, Game};
use super::policy::*;
use super::snapshots::*;
use horizon_client::lan::guest::SavedBody;
use horizon_core::{
    geometry::Vec3,
    random::LegacyRandom,
};
use horizon_protocol::packets::{
    play::{self, Clientbound as C},
    recipes,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
};

use super::super::LanHost;
use super::restore_players::restore_player_motion;

pub fn restore_lan_guests_on_rollback(
    game: &mut Game<'_>,
    host: &mut LanHost,
    snap: &TimelineSnapshot,
    policy: &RollbackPolicy,
    prev_dim: Dim,
    target_dim: Dim,
    is_scrub: bool,
) -> Vec<(u32, Dim, Dim)> {
        let snap_entity_ids: HashSet<i32> = if is_scrub {
            let mut ids = HashSet::new();
            if let Some(level) = snap.levels.get(&target_dim) {
                for m in level.mobs.iter() {
                    ids.insert(m.id as i32);
                }
                for d in level.dropped.iter() {
                    ids.insert(d.id as i32);
                }
                for o in level.orbs.iter() {
                    ids.insert(o.id as i32);
                }
                for t in level.tnts.iter() {
                    ids.insert(t.id as i32);
                }
                for f in level.falling.iter() {
                    ids.insert(f.id as i32);
                }
                for b in level.boats.iter() {
                    ids.insert(b.id as i32);
                }
                for c in level.carts.iter() {
                    ids.insert(c.id as i32);
                }
                for p in level.projectiles.iter() {
                    ids.insert(p.id as i32);
                }
                for tr in level.tridents.iter() {
                    ids.insert(tr.id as i32);
                }
                for r in level.rockets.iter() {
                    ids.insert(r.id as i32);
                }
                for cr in level.crystals.iter() {
                    ids.insert(cr.id as i32);
                }
                for pt in level.paintings.iter() {
                    ids.insert(pt.id as i32);
                }
                for it in level.item_frames.iter() {
                    ids.insert(it.id as i32);
                }
                for a in level.armor_stands.iter() {
                    ids.insert(a.id as i32);
                }
                for cs in level.cushions.iter() {
                    ids.insert(cs.id as i32);
                }
                for oth in level.others.iter() {
                    ids.insert(oth.id as i32);
                }
            }
            ids
        } else {
            HashSet::new()
        };

        let mut seamless_dim_moves: Vec<(u32, Dim, Dim)> = Vec::new();
        for gi in 0..host.hub.guests.len() {
            if !host.hub.guests[gi].placed {
                continue;
            }
            let uuid = host.hub.guests[gi].uuid;
            let conn = host.hub.guests[gi].conn;
            let guest_name = host.hub.guests[gi].name.clone();
            let base_p_policy = with_state(|st| {
                resolve_player_effective_policy(st, policy, is_scrub, uuid, Some(&guest_name))
            });
            let is_singleplayer = host.hub.guests.len() == 1
                || host.owner.as_ref().is_some_and(|o| o.uuid == uuid);
            let is_owner = host.owner.as_ref().is_some_and(|o| o.uuid == uuid);
            let is_anchor = snap.anchor_ids.contains(&uuid) || is_owner;
            let guest_snap = snap.guests.get(&uuid).or_else(|| {
                if is_singleplayer {
                    snap.guests.values().next()
                } else {
                    None
                }
            });
            let api_player_ctrl = with_active_api_plan(|plan_opt| {
                plan_opt.map(|plan| {
                    let mut p_pol = api_effective_player_policy(
                        base_p_policy,
                        uuid,
                        Some(&guest_name),
                        is_anchor,
                        plan,
                    );
                    let custom_res = guest_snap.and_then(|gs| {
                        let g_ref = &host.hub.guests[gi];
                        let ctx = rreturn::api::PlayerEvalCtx {
                            uuid,
                            name: &guest_name,
                            is_anchor,
                            is_death_rollback: plan.is_death_rollback,
                            is_scrub,
                            live_dim: &g_ref.dimension,
                            snapshot_dim: &gs.dimension,
                            live_pos: g_ref.position,
                            snapshot_pos: gs.position,
                            live_health: g_ref.health,
                            snapshot_health: gs.health,
                            live_xp_total: g_ref.xp_total,
                            snapshot_xp_total: gs.xp_total,
                        };
                        api_eval_player_custom(plan, &ctx)
                    });
                    if let Some(ref cr) = custom_res {
                        if let Some(v) = cr.restore_position { p_pol.player_position = v; }
                        if let Some(v) = cr.restore_motion { p_pol.player_motion = v; }
                        if let Some(v) = cr.restore_inventory { p_pol.player_inventory = v; }
                        if let Some(v) = cr.restore_ender_chest { p_pol.player_ender_chest = v; }
                        if let Some(v) = cr.restore_effects { p_pol.player_potion_effects = v; }
                        if let Some(v) = cr.restore_experience { p_pol.player_experience = v; }
                    }
                    let dim_allow = custom_res
                        .as_ref()
                        .and_then(|c| c.restore_dimension)
                        .unwrap_or_else(|| {
                            api_player_dimension_allowed(
                                plan,
                                uuid,
                                Some(&guest_name),
                                is_anchor,
                                p_pol.player_position,
                            )
                        });
                    let adv_allow = api_player_advancements_allowed(
                        plan,
                        uuid,
                        Some(&guest_name),
                        is_anchor,
                    );
                    let (hp_act, food_act, xp_act) =
                        api_player_field_actions(plan, uuid, Some(&guest_name), is_anchor);
                    let (inv_mode, ec_mode, eff_mode) =
                        api_player_inv_modes(plan, uuid, Some(&guest_name), is_anchor);
                    (
                        p_pol,
                        dim_allow,
                        adv_allow,
                        plan.ext_policy.vehicle_mounts,
                        plan.ext_policy.guest_attachments,
                        plan.has_attachments,
                        plan.is_death_rollback,
                        hp_act,
                        food_act,
                        xp_act,
                        inv_mode,
                        ec_mode,
                        eff_mode,
                        custom_res,
                        plan.clone(),
                    )
                })
            });
            let p_policy = api_player_ctrl
                .as_ref()
                .map_or(base_p_policy, |c| c.0);
            let dim_allow = api_player_ctrl
                .as_ref()
                .map_or(p_policy.player_position, |c| c.1);
            let adv_allow = api_player_ctrl
                .as_ref()
                .map_or(true, |c| c.2);
            let allow_vehicle = api_player_ctrl
                .as_ref()
                .map_or(true, |c| c.3);
            let allow_guest_att = api_player_ctrl
                .as_ref()
                .map_or(true, |c| c.4);
            let has_att_rules = api_player_ctrl
                .as_ref()
                .is_some_and(|c| c.5);
            let prev_guest_dim = Dim::from_id(&host.hub.guests[gi].dimension);
            let dim_changed = guest_snap.is_some_and(|gs| {
                dim_allow && host.hub.guests[gi].dimension != gs.dimension
            });
            let tracked = host.hub.guests[gi].tracker.ids();
            if is_scrub && !dim_changed {
                let to_remove: Vec<i32> = tracked
                    .into_iter()
                    .filter(|id| !snap_entity_ids.contains(id))
                    .collect();
                if !to_remove.is_empty() {
                    host.hub.guests[gi]
                        .send(&C::RemoveEntities(play::RemoveEntities { ids: to_remove.clone() }));
                    host.hub.guests.update(gi, |g| {
                        for id in to_remove {
                            g.tracker.forget(id);
                        }
                    });
                }
            } else if !tracked.is_empty() {
                host.hub.guests[gi]
                    .send(&C::RemoveEntities(play::RemoveEntities { ids: tracked }));
                host.hub.guests.update(gi, |g| g.tracker.clear());
            }

            let mut close_windows = vec![0i32];
            if let Some(m) = &host.hub.guests[gi].menu {
                close_windows.push(m.window);
            }
            if p_policy.player_inventory {
                close_windows.extend(host.rreturn_clear_guest_menus(conn));
                if let Some(play_state) = host.play.get_mut(&conn) {
                    if let Some(lec) = play_state.lectern.take() {
                        close_windows.push(lec.window);
                    }
                    if let Some(merch) = play_state.merchant.take() {
                        close_windows.push(merch.window);
                    }
                    if let Some(mw) = play_state.mount_window.take() {
                        close_windows.push(mw.window);
                    }
                }
                host.hub.close_container(conn);
                close_windows.sort_unstable();
                close_windows.dedup();
                for w in close_windows {
                    host.hub.guests[gi]
                        .send(&C::ContainerClose(play::ContainerClose { container: w }));
                }
            }
            if prev_dim != target_dim {
                host.hub.guests[gi].send(&C::StopSound(play::StopSound {
                    source: None,
                    sound: None,
                }));
            }
            host.hub.guests.update(gi, |g| {
                g.landing = false;
                g.tp_held = false;
            });

            if let Some(gs) = guest_snap {
                let ent_id = host.hub.guests[gi].entity_id as i32;
                let has_eff_mode = api_player_ctrl
                    .as_ref()
                    .is_some_and(|c| !matches!(c.12, rreturn::api::EffectsRestoreMode::Default));
                let has_inv_mode = api_player_ctrl
                    .as_ref()
                    .is_some_and(|c| !matches!(c.10, rreturn::api::InventoryRestoreMode::Default));
                let old_effects: Vec<&'static str> = if p_policy.player_potion_effects || has_eff_mode {
                    let mut ids = std::collections::HashSet::new();
                    for e in &host.hub.guests[gi].effects.list {
                        ids.insert(e.id);
                    }
                    for s in &host.hub.guests[gi].sent_effects {
                        ids.insert(s.id);
                    }
                    if is_singleplayer {
                        for e in &game.potions.effects.list {
                            ids.insert(e.id);
                        }
                    }
                    ids.into_iter().collect()
                } else {
                    Vec::new()
                };
                host.hub.guests.update(gi, |g| {
                    if let Some(ov_pos) = api_player_ctrl
                        .as_ref()
                        .and_then(|c| c.13.as_ref().and_then(|cr| cr.override_pos))
                    {
                        g.position = ov_pos;
                        g.previous_position = ov_pos;
                        g.first_good = ov_pos;
                    } else if p_policy.player_position {
                        if dim_allow {
                            g.dimension = horizon_core::LevelName::from(gs.dimension.as_str());
                        }
                        g.position = gs.position;
                        g.previous_position = gs.position;
                        g.first_good = gs.position;
                        g.yaw = gs.yaw;
                        g.pitch = gs.pitch;
                        g.head_yaw = gs.head_yaw;
                        g.on_ground = gs.on_ground;
                    } else if dim_allow && g.dimension != gs.dimension {
                        g.dimension = horizon_core::LevelName::from(gs.dimension.as_str());
                    }
                    if p_policy.player_abilities {
                        g.game_mode = gs.game_mode;
                        g.previous_game_mode = gs.previous_game_mode;
                        g.abilities.update_for_mode(gs.game_mode);
                        g.abilities.flying = gs.flying;
                        g.abilities.flying_speed = gs.flying_speed;
                        g.abilities.may_fly = gs.allow_flight;
                    }
                    if p_policy.player_motion {
                        let want_sprint = if is_scrub { false } else { gs.sprinting };
                        g.sprinting = want_sprint;
                        g.client_sprinting = want_sprint;
                        g.sneaking = gs.sneaking;
                        g.fall_flying = gs.fall_flying;
                        g.client_is_floating = false;
                        g.above_ground_ticks = 0;
                        g.rests_on_ground = gs.on_ground;
                        g.moves.clear();
                        g.move_packet_queue.clear();
                        g.moves_from_ground = gs.on_ground;
                        g.known_movement = [0.0; 3];
                    }
                    g.sleeping = gs.sleeping;
                    g.shoulders = gs.shoulders;
                    g.living_flags = gs.living_flags;
                    g.stuck = gs.stuck;
                    g.bed = gs.bed;
                    g.woke_from = None;
                    g.sent_bed = None;
                    g.sleep_timer = gs.sleep_timer;

                    if allow_vehicle {
                        let prev_vehicle = g.vehicle;
                        g.vehicle = gs.vehicle;
                        g.vehicle_order = gs.vehicle_order;
                        g.vehicle_good = gs.vehicle_good;
                        g.vehicle_rests = false;
                        g.vehicle_floating = false;
                        g.above_ground_vehicle_ticks = 0;
                        if prev_vehicle != gs.vehicle {
                            if let Some(old_v) = prev_vehicle {
                                g.send(&C::SetPassengers(play::SetPassengers {
                                    vehicle: old_v as i32,
                                    passengers: Vec::new(),
                                }));
                            }
                            if let Some(new_v) = gs.vehicle {
                                g.send(&C::SetPassengers(play::SetPassengers {
                                    vehicle: new_v as i32,
                                    passengers: vec![g.entity_id],
                                }));
                            }
                        }
                    }

                    if p_policy.player_spawn_point {
                        g.spawn = gs.spawn;
                        g.respawn_elsewhere = gs.respawn_elsewhere.clone();
                    }
                    g.last_death = gs.last_death.clone();
                    if let Some(ov_hp) = api_player_ctrl
                        .as_ref()
                        .and_then(|c| c.13.as_ref().and_then(|cr| cr.override_health))
                    {
                        g.health = ov_hp.max(1.0);
                        g.saved_absorption = Some(gs.absorption);
                    } else if let Some(ref c) = api_player_ctrl
                        && c.7 != rreturn::api::PlayerFieldAction::Default
                    {
                        g.health = api_resolve_f32(c.7, g.health, gs.health, p_policy.player_health, c.6).max(1.0);
                        if g.health == gs.health.max(1.0) {
                            g.saved_absorption = Some(gs.absorption);
                        }
                    } else if p_policy.player_health {
                        g.health = gs.health.max(1.0);
                        g.saved_absorption = Some(gs.absorption);
                    }
                    if let Some(ref c) = api_player_ctrl
                        && c.8 != rreturn::api::PlayerFieldAction::Default
                    {
                        let target_food = api_resolve_i32(c.8, g.food, gs.food, p_policy.player_hunger, c.6);
                        if target_food == gs.food {
                            g.saturation = gs.saturation;
                        }
                        g.food = target_food;
                    } else if p_policy.player_hunger {
                        g.food = gs.food;
                        g.saturation = gs.saturation;
                    }
                    if let Some(ref c) = api_player_ctrl
                        && c.9 != rreturn::api::PlayerFieldAction::Default
                    {
                        let want_xp = api_resolve_i32(c.9, g.xp_total, gs.xp_total, p_policy.player_experience, c.6);
                        if want_xp == gs.xp_total {
                            g.xp_level = gs.xp_level;
                            g.xp_progress = gs.xp_progress;
                            g.xp_total = gs.xp_total;
                            g.xp_seed = gs.xp_seed;
                        }
                    } else if p_policy.player_experience {
                        g.xp_level = gs.xp_level;
                        g.xp_progress = gs.xp_progress;
                        g.xp_total = gs.xp_total;
                        g.xp_seed = gs.xp_seed;
                    }
                    if let Some(ref c) = api_player_ctrl
                        && !matches!(c.10, rreturn::api::InventoryRestoreMode::Default)
                    {
                        g.inventory = api_merge_inventory_slots(
                            &c.10,
                            uuid,
                            false,
                            &g.inventory,
                            &gs.inventory,
                            p_policy.player_inventory,
                            is_scrub,
                        );
                        let (armor, off) = api_merge_armor_and_offhand(
                            &c.10,
                            &g.armor,
                            &gs.armor,
                            &g.offhand,
                            &gs.offhand,
                            p_policy.player_inventory,
                        );
                        g.armor = armor;
                        g.offhand = off;
                        if matches!(c.10, rreturn::api::InventoryRestoreMode::Overwrite)
                            || (p_policy.player_inventory
                                && !matches!(
                                    c.10,
                                    rreturn::api::InventoryRestoreMode::KeepHotbar
                                        | rreturn::api::InventoryRestoreMode::PreserveLive
                                ))
                        {
                            g.selected = gs.selected;
                        }
                        g.craft_grid = gs.craft_grid.clone();
                        g.craft_result = gs.craft_result.clone();
                        g.carried = gs.carried.clone();
                    } else if p_policy.player_inventory {
                        g.inventory = gs.inventory.clone();
                        g.armor = gs.armor.clone();
                        g.offhand = gs.offhand.clone();
                        g.selected = gs.selected;
                        g.craft_grid = gs.craft_grid.clone();
                        g.craft_result = gs.craft_result.clone();
                        g.carried = gs.carried.clone();
                    }
                    if let Some(ref c) = api_player_ctrl
                        && !matches!(c.11, rreturn::api::InventoryRestoreMode::Default)
                    {
                        g.ender_items = api_merge_inventory_slots(
                            &c.11,
                            uuid,
                            true,
                            &g.ender_items,
                            &gs.ender_items,
                            p_policy.player_ender_chest,
                            is_scrub,
                        );
                    } else if p_policy.player_ender_chest {
                        g.ender_items = gs.ender_items.clone();
                    }
                    if let Some(ref c) = api_player_ctrl
                        && !matches!(c.12, rreturn::api::EffectsRestoreMode::Default)
                    {
                        g.effects.list = api_merge_potion_effects(
                            &c.12,
                            &g.effects.list,
                            &gs.effects,
                            p_policy.player_potion_effects,
                        );
                        g.effects.tick_count = gs.effects_tick_count;
                        g.effects.changes = gs.effects_changes;
                    } else if p_policy.player_potion_effects {
                        g.effects.list = gs.effects.clone();
                        g.effects.tick_count = gs.effects_tick_count;
                        g.effects.changes = gs.effects_changes;
                    }
                    if p_policy.player_recipe_book {
                        g.recipe_book = gs.recipe_book.clone();
                        g.send(&C::RecipeBookSettings(recipes::RecipeBookSettings {
                            books: std::array::from_fn(|idx| {
                                (g.recipe_book.open[idx], g.recipe_book.filtering[idx])
                            }),
                        }));
                    }
                    if adv_allow {
                        g.advancements = gs.advancements.clone();
                        g.advancements_visible.clear();
                        g.advancements_changed.clear();
                    }
                    g.dead = false;
                    g.death_time = 0;
                    g.loading = false;
                    g.load_timeout = 0;
                    g.sent_health = None;
                    g.sent_xp = None;
                    if p_policy.player_position {
                        g.awaiting_teleport = None;
                    }
                    g.send(&C::SetHealth(play::SetHealth {
                        health: g.health,
                        food: g.food,
                        saturation: g.saturation,
                    }));
                    g.send(&C::GameEvent(play::GameEvent {
                        event: 3,
                        param: g.game_mode as f32,
                    }));
                    g.send(&g.abilities_packet());
                    g.seen_credits = gs.seen_credits;
                    g.post_effects = gs.post_effects.clone();
                    g.post_effects_dirty = true;
                    if let Some(ref c) = api_player_ctrl {
                        if has_att_rules {
                            let merged = api_merge_attachments(
                                &g.attachments,
                                &gs.attachments,
                                rreturn::api::AttachmentHolderKind::Guest,
                                &g.dimension,
                                None,
                                None,
                                Some(uuid),
                                allow_guest_att,
                                &c.14,
                            );
                            *g.attachments = merged;
                        } else if allow_guest_att {
                            g.attachments = gs.attachments.clone();
                        }
                    } else {
                        g.attachments = gs.attachments.clone();
                    }
                    g.saved = gs.saved.clone();
                    g.equipment = Default::default();
                    if p_policy.player_inventory {
                        g.location_equipment = [
                            g.inventory.get(g.selected).cloned().flatten(),
                            g.offhand.clone(),
                            g.armor[3].clone(),
                            g.armor[2].clone(),
                            g.armor[1].clone(),
                            g.armor[0].clone(),
                            None,
                            None,
                        ];
                        g.force_location_effects = false;
                        g.sent_carried = None;
                    }
                    g.anticheat = Default::default();
                    g.record = None;
                    g.replay = None;
                    if let Ok(mut ch) = g.changes.lock() {
                        ch.clear();
                    }
                    g.sent_air = (-1, -1.0);
                    g.sent_frozen = -1;
                    if policy.world_weather {
                        let rain_level = if snap.weather.raining { 1.0 } else { 0.0 };
                        let thunder_level = if snap.weather.thundering { 1.0 } else { 0.0 };
                        g.send(&C::GameEvent(play::GameEvent {
                            event: if snap.weather.raining { 2 } else { 1 },
                            param: 0.0,
                        }));
                        g.send(&C::GameEvent(play::GameEvent {
                            event: 7,
                            param: rain_level,
                        }));
                        g.send(&C::GameEvent(play::GameEvent {
                            event: 8,
                            param: thunder_level,
                        }));
                    }
                    g.sent_shared ^= -128;
                    g.sent_shoulders = [Some(-999), Some(-999)];
                    let synced_attrs = g.motion.as_mut().map(|m| {
                        restore_player_motion(m, gs, &p_policy, snap.game_time, is_scrub);
                        horizon_client::lan::attributes::syncable(&m.attributes)
                    });
                    let (body_fire, body_air, body_fall, body_vel, body_exh, body_ft, body_frozen, body_sneak, body_ff, body_sprint) =
                        if let Some(m) = g.motion.as_deref() {
                            (
                                m.fire_ticks,
                                m.air,
                                m.fall_distance,
                                [m.velocity.x, m.velocity.y, m.velocity.z],
                                m.health.food.exhaustion,
                                m.health.food.timer,
                                m.ticks_frozen,
                                m.shift_key_down,
                                m.fall_flying,
                                m.sprinting,
                            )
                        } else {
                            (
                                if p_policy.player_health { gs.fire_ticks } else { 0 },
                                if p_policy.player_health { gs.air } else { 300 },
                                if p_policy.player_motion { gs.fall_distance } else { 0.0 },
                                if p_policy.player_motion { [gs.velocity.x, gs.velocity.y, gs.velocity.z] } else { [0.0; 3] },
                                if p_policy.player_hunger { gs.exhaustion } else { 0.0 },
                                if p_policy.player_hunger { gs.food_timer } else { 0 },
                                if p_policy.player_health { gs.ticks_frozen } else { 0 },
                                g.sneaking,
                                g.fall_flying,
                                g.sprinting,
                            )
                        };
                    g.loaded_body = Some(SavedBody {
                        fire_ticks: body_fire,
                        air: body_air,
                        fall_distance: body_fall,
                        velocity: body_vel,
                        food_exhaustion: body_exh,
                        food_tick_timer: body_ft,
                        ticks_frozen: body_frozen,
                        tick_count: g.motion.as_deref().map_or(0, |m| m.health.tick_count),
                        invulnerable: false,
                        invulnerable_time: 0,
                        impulse: Default::default(),
                        spawn_extra_particles_on_fall: g
                            .motion
                            .as_deref()
                            .is_some_and(|m| m.spawn_extra_particles_on_fall),
                        no_gravity: g.motion.as_deref().is_some_and(|m| m.no_gravity),
                    });
                    if let Some(values) = synced_attrs
                        && !values.is_empty()
                    {
                        g.send(&C::UpdateAttributes(play::UpdateAttributes {
                            id: g.entity_id,
                            values,
                        }));
                    }
                    let pose_now = g.pose();
                    g.sent_pose = pose_now;
                    let mut shared_flags: i8 = 0;
                    if body_fire > 0 {
                        shared_flags |= 0x01;
                    }
                    if body_sneak {
                        shared_flags |= 0x02;
                    }
                    if !is_scrub && body_sprint {
                        shared_flags |= 0x08;
                    }
                    if body_ff {
                        shared_flags |= 0x80u8 as i8;
                    }

                    g.send(&C::SetEntityData(play::SetEntityData {
                        id: g.entity_id,
                        values: vec![
                            (
                                0,
                                horizon_protocol::entity_data::serializer::BYTE,
                                horizon_protocol::entity_data::Value::Byte(shared_flags),
                            ),
                            (
                                6,
                                horizon_protocol::entity_data::serializer::POSE,
                                horizon_protocol::entity_data::Value::Id(pose_now.id()),
                            ),
                            (
                                7,
                                horizon_protocol::entity_data::serializer::INT,
                                horizon_protocol::entity_data::Value::Int(body_frozen),
                            ),
                            (
                                8,
                                horizon_protocol::entity_data::serializer::BYTE,
                                horizon_protocol::entity_data::Value::Byte(g.living_flags),
                            ),
                            (
                                12,
                                horizon_protocol::entity_data::serializer::INT,
                                horizon_protocol::entity_data::Value::Int(g.stuck.0),
                            ),
                            (
                                13,
                                horizon_protocol::entity_data::serializer::INT,
                                horizon_protocol::entity_data::Value::Int(g.stuck.1),
                            ),
                        ],
                    }));
                    if p_policy.player_inventory || has_inv_mode {
                        g.send(&C::SetHeldSlot(play::SetHeldSlot {
                            slot: g.selected as i32,
                        }));
                    }

                    if is_scrub && dim_changed && is_owner {
                        let hub_ticks = host.hub.ticks;
                        let target_chunks: horizon_client::fast_hash::FxHashSet<(i32, i32)> =
                            game.world.chunks.keys().copied().collect();
                        let new_cx = (gs.position[0].floor() as i32) >> 4;
                        let new_cz = (gs.position[2].floor() as i32) >> 4;
                        g.level_entered = hub_ticks;
                        g.collision_exclusions.clear();
                        g.watched.clear();
                        g.sent_chunks = target_chunks;
                        g.far_sent_chunks.clear();
                        g.chunk_queue.clear();
                        g.far_queue.clear();
                        g.center = None;
                        g.center_sent = Some((new_cx, new_cz));
                        g.send(&C::SetChunkCacheCenter(play::SetChunkCacheCenter {
                            x: new_cx,
                            z: new_cz,
                        }));
                    } else if let Some(active_snap_chunks) =
                        snap.levels.get(&game.dim).map(|l| &l.chunks)
                    {
                        let new_cx = (gs.position[0].floor() as i32) >> 4;
                        let new_cz = (gs.position[2].floor() as i32) >> 4;
                        let chunks_stale = g
                            .sent_chunks
                            .iter()
                            .any(|k| !active_snap_chunks.contains_key(k));
                        let center_stale = g.center != Some((new_cx, new_cz));
                        if chunks_stale || (is_scrub && center_stale) {
                            if is_scrub && is_owner {
                                g.sent_chunks = active_snap_chunks.keys().copied().collect();
                                g.far_sent_chunks.clear();
                                g.chunk_queue.clear();
                                g.far_queue.clear();
                                g.center = None;
                                g.center_sent = Some((new_cx, new_cz));
                                g.send(&C::SetChunkCacheCenter(play::SetChunkCacheCenter {
                                    x: new_cx,
                                    z: new_cz,
                                }));
                            } else {
                                let forget: Vec<_> = g
                                    .sent_chunks
                                    .iter()
                                    .copied()
                                    .filter(|k| !active_snap_chunks.contains_key(k))
                                    .collect();
                                for (x, z) in forget {
                                    g.sent_chunks.remove(&(x, z));
                                    g.far_sent_chunks.remove(&(x, z));
                                    g.send(&C::ForgetLevelChunk(play::ForgetLevelChunk {
                                        pos: [x, z],
                                    }));
                                }
                                g.chunk_queue.clear();
                                g.far_queue.clear();
                                g.center = None;
                            }
                        }
                    }

                    if policy.server_game_rules {
                        g.send(&C::TickingState(play::TickingState {
                            rate: snap.clock_rate,
                            frozen: snap.clock_frozen,
                        }));
                    }
                    if policy.world_difficulty {
                        g.send(&C::ChangeDifficulty(play::ChangeDifficulty {
                            difficulty: i32::from(snap.difficulty),
                            locked: snap.difficulty_locked,
                        }));
                    }
                    if policy.world_spawn
                        && let Some(pos) = snap.world_spawn
                    {
                        g.send(&C::SetDefaultSpawnPosition(play::SetDefaultSpawnPosition {
                            pos: play::GlobalPos {
                                dimension: "minecraft:overworld".to_owned(),
                                pos,
                            },
                            yaw: snap.world_spawn_angle[0],
                            pitch: snap.world_spawn_angle[1],
                        }));
                    }

                    if policy.server_bossbars
                        && dim_changed
                        && Dim::from_id(&gs.dimension) != Dim::End
                    {
                        let dragon_bar_id =
                            horizon_client::bossbar::stable_uuid("minecraft:ender_dragon");
                        g.send(&C::BossEvent(play::BossEvent {
                            id: dragon_bar_id,
                            action: play::BossAction::Remove,
                        }));
                    }
                });

                let mut cd_packets: Vec<(String, i32)> = Vec::new();
                if let Some(play_state) = host.play.get_mut(&conn) {
                    let prev_shield_cd = play_state.shield_cooldown;
                    let prev_cooldowns = std::mem::take(&mut play_state.cooldowns);
                    let prev_stats = std::mem::take(&mut play_state.stats);
                    let prev_hook = play_state.hook.extract();
                    let prev_left_game = play_state.left_game;
                    let prev_menus = if !p_policy.player_inventory {
                        Some((
                            play_state.lectern.take(),
                            play_state.merchant.take(),
                            play_state.mount_window.take(),
                        ))
                    } else {
                        None
                    };

                    *play_state = Default::default();
                    play_state.left_game = prev_left_game;

                    if let Some((lec, merch, mw)) = prev_menus {
                        play_state.lectern = lec;
                        play_state.merchant = merch;
                        play_state.mount_window = mw;
                    }

                    if p_policy.player_cooldowns {
                        if !prev_cooldowns.is_empty() || !gs.cooldowns.is_empty() {
                            let old_cds = extract_active_cooldowns(&prev_cooldowns);
                            let new_cds = extract_active_cooldowns(&gs.cooldowns);
                            for (old_grp, _) in &old_cds {
                                if !new_cds.iter().any(|(new_grp, _)| new_grp == old_grp) {
                                    cd_packets.push((old_grp.to_string(), 0));
                                }
                            }
                            for (new_grp, ticks) in new_cds {
                                cd_packets.push((new_grp.to_string(), ticks));
                            }
                            play_state.cooldowns = gs.cooldowns.clone();
                        }
                        play_state.shield_cooldown = gs.shield_cooldown;
                    } else {
                        play_state.shield_cooldown = prev_shield_cd;
                        play_state.cooldowns = prev_cooldowns;
                    }

                    if p_policy.player_stats {
                        play_state.stats.values = gs.stats.clone();
                        play_state.stats.mark_all_dirty();
                        play_state.stats.events.clear();
                    } else {
                        play_state.stats = prev_stats;
                    }

                    if policy.entities_presence {
                        if let Some(hs) = &gs.hook {
                            let mut h = prev_hook.unwrap_or_else(|| {
                                fishing::Hook::rreturn_create_full(
                                    hs.id,
                                    hs.position,
                                    hs.previous,
                                    hs.velocity,
                                    hs.rng_state,
                                    hs.nibble,
                                    hs.time_until_lured,
                                    hs.time_until_hooked,
                                    hs.fish_angle,
                                    hs.open_water,
                                    hs.state_bobbing,
                                )
                            });
                            h.position = Vec3::new(hs.position[0], hs.position[1], hs.position[2]);
                            h.previous = Vec3::new(hs.previous[0], hs.previous[1], hs.previous[2]);
                            h.velocity = Vec3::new(hs.velocity[0], hs.velocity[1], hs.velocity[2]);
                            h.nibble = hs.nibble;
                            h.time_until_lured = hs.time_until_lured;
                            h.time_until_hooked = hs.time_until_hooked;
                            h.fish_angle = hs.fish_angle;
                            h.open_water = hs.open_water;
                            if hs.state_bobbing {
                                h.state = fishing::State::Bobbing;
                            }
                            if hs.rng_state != 0 {
                                h.random = horizon_core::random::EntityRandom::own(LegacyRandom::from_state(hs.rng_state));
                            }
                            play_state.hook.replace(h);
                        }
                    } else if let Some(h) = prev_hook {
                        play_state.hook.replace(h);
                    } else {
                        play_state.hook.discard();
                    }
                }
                for (group, duration) in cd_packets {
                    host.hub.guests[gi].send(&C::Cooldown(play::Cooldown { group, duration }));
                }
                if is_scrub && p_policy.player_inventory {
                    host.rreturn_restore_guest_play_continuity(conn, gs.play_continuity.as_deref());
                }

                if p_policy.player_abilities {
                    host.hub
                        .set_game_mode(conn, gs.game_mode, &game.world, Some(game.collision));
                }
                if p_policy.player_position {
                    if dim_changed && !(is_scrub && is_owner) {
                        let target_dim = Dim::from_id(&gs.dimension);
                        game.level_teleports
                            .push(super::super::server_travel::LevelTeleport {
                                conn,
                                dim: target_dim,
                                from: None,
                                at: gs.position,
                                rotation: Some([gs.yaw, gs.pitch]),
                                vehicle: None,
                                hurt: None,
                            });
                    } else {
                        if dim_changed && is_scrub && is_owner {
                            seamless_dim_moves.push((conn, prev_guest_dim, Dim::from_id(&gs.dimension)));
                        }
                        host.hub.teleport(gi, Some(gs.position));
                        if p_policy.player_motion
                            && (gs.velocity.x != 0.0 || gs.velocity.y != 0.0 || gs.velocity.z != 0.0)
                        {
                            let target_id = host.hub.guests[gi].entity_id;
                            host.hub.guests[gi].send(&C::SetEntityMotion(play::SetEntityMotion {
                                id: target_id,
                                velocity: [gs.velocity.x, gs.velocity.y, gs.velocity.z],
                            }));
                        }
                    }
                }
                if p_policy.player_inventory || has_inv_mode {
                    host.hub.send_inventory(gi);
                }
                if p_policy.player_potion_effects || has_eff_mode {
                    let final_effs = host.hub.guests[gi].effects.list.clone();
                    for old_id in old_effects {
                        if !final_effs.iter().any(|new_e| new_e.id == old_id) {
                            let full_id = if old_id.contains(':') {
                                old_id.to_string()
                            } else {
                                format!("minecraft:{}", old_id)
                            };
                            if let Some(effect_id) = host.hub.registry_id("minecraft:mob_effect", &full_id) {
                                let target_id = host.hub.guests[gi].entity_id;
                                host.hub.guests[gi].send(&C::RemoveMobEffect(play::RemoveMobEffect {
                                    id: target_id,
                                    effect: effect_id,
                                }));
                            }
                        }
                    }
                    host.hub.send_active_effects(gi);
                }
                if policy.entities_presence {
                    if let Some(hs) = &gs.hook {
                        if is_singleplayer || host.owner.as_ref().is_some_and(|o| o.uuid == uuid) {
                            game.rreturn_restore_hook_full(
                                hs.id,
                                hs.position,
                                hs.previous,
                                hs.velocity,
                                hs.rng_state,
                                hs.nibble,
                                hs.time_until_lured,
                                hs.time_until_hooked,
                                hs.fish_angle,
                                hs.open_water,
                                hs.state_bobbing,
                            );
                        } else if let Some(h) = game.hook.as_mut() {
                            h.position = Vec3::new(hs.position[0], hs.position[1], hs.position[2]);
                            h.previous = Vec3::new(hs.previous[0], hs.previous[1], hs.previous[2]);
                            h.velocity = Vec3::new(hs.velocity[0], hs.velocity[1], hs.velocity[2]);
                            h.nibble = hs.nibble;
                            h.time_until_lured = hs.time_until_lured;
                            h.time_until_hooked = hs.time_until_hooked;
                            h.fish_angle = hs.fish_angle;
                            h.open_water = hs.open_water;
                            if hs.state_bobbing {
                                h.state = fishing::State::Bobbing;
                            }
                            if hs.rng_state != 0 {
                                h.random = horizon_core::random::EntityRandom::own(LegacyRandom::from_state(hs.rng_state));
                            }
                        } else {
                            game.spawn_remote_hook(
                                hs.id,
                                [0; 4],
                                Vec3::new(hs.velocity[0], hs.velocity[1], hs.velocity[2]),
                                Vec3::new(hs.position[0], hs.position[1], hs.position[2]),
                                ent_id,
                            );
                        }
                    } else if let Some(h) = game.hook.extract() {
                        game.remove_remote_hook(h.id());
                    }
                }

                host.hub.flush_progress(conn);
            } else if policy.reset_new_player_inventory {
                if let Some(play_state) = host.play.get_mut(&conn) {
                    *play_state = Default::default();
                }
                host.hub.guests.update(gi, |g| {
                    g.inventory = vec![None; 36];
                    g.armor = [None, None, None, None];
                    g.offhand = None;
                    g.ender_items = vec![None; 27];
                    g.carried = None;
                });
                host.hub.send_inventory(gi);
            }
        }

    seamless_dim_moves
}
