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

use super::restore_remote_guests::restore_lan_guests_on_rollback;

pub fn restore_player_motion(
    m: &mut horizon_client::motion::PlayerMotion,
    gs: &GuestSnapshot,
    policy: &RollbackPolicy,
    snap_game_time: i64,
    is_scrub: bool,
) {
    let keep_pos = (
        m.position,
        m.old_position,
        m.yaw,
        m.head_yaw,
        m.pitch,
        m.ground,
        m.pose,
        m.dimensions,
        m.scale,
    );
    let keep_mot = (
        m.velocity,
        m.fall_distance,
        m.sprinting,
        m.sprint_input,
        m.shift_key_down,
        m.local_crouching,
        m.fall_flying,
        m.fall_fly_ticks,
        m.glide_ending,
        m.swimming,
        m.stuck_multiplier,
        m.piston,
        m.impulse,
    );
    let keep_hp = (
        m.health.health(),
        m.health.absorption(),
        m.fire_ticks,
        m.air,
        m.ticks_frozen,
    );
    let keep_food = m.health.food;
    let keep_abil = (
        m.invulnerable,
        m.may_fly,
        m.spectator,
        m.flying,
        m.flying_speed,
    );

    if let Some(saved_m) = &gs.motion {
        *m = saved_m.clone();
        if !policy.player_position {
            m.position = keep_pos.0;
            m.old_position = keep_pos.1;
            m.yaw = keep_pos.2;
            m.head_yaw = keep_pos.3;
            m.pitch = keep_pos.4;
            m.ground = keep_pos.5;
            m.pose = keep_pos.6;
            m.dimensions = keep_pos.7;
            m.scale = keep_pos.8;
        }
        if !policy.player_motion {
            m.velocity = keep_mot.0;
            m.fall_distance = keep_mot.1;
            m.sprinting = keep_mot.2;
            m.sprint_input = keep_mot.3;
            m.shift_key_down = keep_mot.4;
            m.local_crouching = keep_mot.5;
            m.fall_flying = keep_mot.6;
            m.fall_fly_ticks = keep_mot.7;
            m.glide_ending = keep_mot.8;
            m.swimming = keep_mot.9;
            m.stuck_multiplier = keep_mot.10;
            m.piston = keep_mot.11;
            m.impulse = keep_mot.12;
        }
        if is_scrub {
            m.sprint_input = Default::default();
            let _ = m.set_sprinting(false);
            if let Ok(spd) = m.attribute("minecraft:movement_speed") {
                m.speed = spd as f32;
            }
        }
        if !policy.player_health {
            let _ = m.set_health(keep_hp.0.max(1.0), false);
            let _ = m.internal_set_absorption(keep_hp.1);
            m.fire_ticks = keep_hp.2;
            m.air = keep_hp.3;
            m.ticks_frozen = keep_hp.4;
        } else {
            let _ = m.set_health(gs.health.max(1.0), false);
            let _ = m.internal_set_absorption(gs.absorption);
        }
        if !policy.player_hunger {
            m.health.food = keep_food;
        }
        if !policy.player_abilities {
            m.invulnerable = keep_abil.0;
            m.may_fly = keep_abil.1;
            m.spectator = keep_abil.2;
            m.flying = keep_abil.3;
            m.flying_speed = keep_abil.4;
        }
    } else {
        let is_invuln = gs.game_mode == 1 || gs.game_mode == 3;
        let is_spectator = gs.game_mode == 3;
        if let Some(tag) = &gs.saved {
            let _ = m.apply_saved_attributes(tag.get("attributes"));
        }
        if policy.player_abilities {
            m.invulnerable = is_invuln;
            m.may_fly = is_invuln || gs.allow_flight;
            m.spectator = is_spectator;
            m.flying = gs.flying;
            m.flying_speed = gs.flying_speed;
        }
        if policy.player_position {
            let pos = Vec3::new(gs.position[0], gs.position[1], gs.position[2]);
            m.position = pos;
            m.old_position = pos;
            m.yaw = gs.yaw;
            m.head_yaw = gs.head_yaw;
            m.pitch = gs.pitch;
            m.ground = gs.ground;
            m.sleeping = gs.sleeping;
        }
        if policy.player_motion {
            m.velocity = gs.velocity;
            m.fall_distance = gs.fall_distance;
            let want_sprint = if is_scrub { false } else { gs.sprinting };
            let _ = m.set_sprinting(want_sprint);
            if is_scrub {
                m.sprint_input = Default::default();
            }
            if let Ok(spd) = m.attribute("minecraft:movement_speed") {
                m.speed = spd as f32;
            }
            m.shift_key_down = gs.sneaking;
            m.local_crouching = gs.sneaking;
            m.fall_flying = gs.fall_flying;
            if !gs.fall_flying {
                m.fall_fly_ticks = 0;
            }
            m.glide_ending = false;
            m.swimming = false;
            m.stuck_multiplier = Vec3::ZERO;
            m.piston = Default::default();
            m.impulse = Default::default();
            m.spawn_extra_particles_on_fall = false;
            m.auto_spin_attack_ticks = 0;
            m.auto_spin_attack_dmg = 0.0;
            m.fluids = Default::default();
            m.in_powder_snow = false;
            m.was_in_powder_snow = false;
        }
        if policy.player_health {
            m.fire_ticks = gs.fire_ticks;
            m.air = gs.air;
            m.ticks_frozen = gs.ticks_frozen;
            let _ = m.set_health(gs.health.max(1.0), false);
            let _ = m.internal_set_absorption(gs.absorption);
        }
        if policy.player_hunger {
            m.health.food.food = gs.food;
            m.health.food.saturation = gs.saturation;
            m.health.food.exhaustion = gs.exhaustion;
            m.health.food.timer = gs.food_timer;
        }
    }

    m.events.clear();
    m.health.dead = false;
    m.health.game_time = snap_game_time;
    m.health.hurt.no_action_time = 0;
    m.health.hurt.cooldown = 0;
    m.health.hurt.last_hurt = 0.0;
    m.health.hurt.hurt_duration = 0;
    m.health.hurt.hurt_time = 0;
    m.health.hurt.last_source = None;
    m.health.hurt.last_stamp = 0;
    m.health.hurt_animation_time = 0;
    m.health.hurt_dir = 0.0;
    m.health.indicated_dir = None;
}

pub fn restore_offline_files(
    saved: &HashMap<PathBuf, Vec<u8>>,
    base_policy: &RollbackPolicy,
    is_scrub: bool,
) {
    for (path, bytes) in saved {
        let is_stat = path.to_string_lossy().contains("stats");
        if is_stat {
            let uuid_opt = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| u128::from_str_radix(&s.replace('-', ""), 16).ok());
            let allow_stats = match uuid_opt {
                Some(uuid) => with_state(|st| {
                    resolve_player_effective_policy(st, base_policy, is_scrub, uuid, None).player_stats
                }),
                None => base_policy.player_stats,
            };
            if !allow_stats {
                continue;
            }
        }
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, bytes);
    }
}

pub fn restore_players_on_rollback(
    game: &mut Game<'_>,
    snap: &TimelineSnapshot,
    policy: &RollbackPolicy,
    prev_dim: Dim,
    target_dim: Dim,
    is_scrub: bool,
) {
    let net_clock_rate = game.network_clock_rate();
    if let Some(mut host) = game.lan.take() {
        if policy.server_world_border && prev_dim != target_dim {
            host.border_sent = None;
        }
        if policy.entities_presence {
            host.mob_players = snap.mob_players.clone();
        }
        if !is_scrub {
            host.states.clear();
            host.states_next_entity = None;
            host.broken.clear();
            host.commands.clear();
            host.poses.clear();
            host.quiet.clear();
            host.waypoints.clear();
            host.waypoint_dead.clear();
            host.idle_states = Default::default();
        }
        let allow_adv = with_active_api_plan(|p| p.is_none_or(|plan| plan.ext_policy.advancements));
        if allow_adv {
            host.hub.native_advancement_grants.clear();
        }

        let seamless_dim_moves = restore_lan_guests_on_rollback(
            game, &mut host, snap, policy, prev_dim, target_dim, is_scrub,
        );
        if !game.level_teleports.is_empty() {
            game.run_level_teleports();
        }
        game.server_trips.clear();
        game.teleport_notes.clear();
        game.spawn_wait.clear();
        for gi in 0..host.hub.guests.len() {
            let conn = host.hub.guests[gi].conn;
            host.hub.guests.update(gi, |g| {
                g.landing = false;
                g.tp_held = false;
                g.loading = false;
                g.load_timeout = 0;
            });
            if let Some(play_state) = host.play.get_mut(&conn) {
                play_state.portal = Default::default();
            }
        }
        game.portals = Default::default();
        if policy.player_inventory {
            host.hub.native_menu_events.clear();
        }
        host.hub.native_tracking.clear();
        host.hub.attachment_snapshots.clear();
        if let Some(far) = host.hub.far.as_mut() {
            far.forget_level();
        }
        let _ = horizon_client::lan::handoff::take_changed(target_dim.id());
        if policy.world_time {
            let overworld_clock = host
                .hub
                .sync_data()
                .id("minecraft:world_clock", "minecraft:overworld")
                .unwrap_or(0);
            let packet = horizon_protocol::packets::play::Clientbound::SetTime(
                horizon_protocol::packets::play::SetTime {
                    game_time: game.world.game_time,
                    clocks: vec![horizon_protocol::packets::play::ClockState {
                        clock: overworld_clock,
                        total_ticks: game.world.day_time,
                        partial_tick: 0.0,
                        rate: net_clock_rate,
                    }],
                },
            );
            host.hub.broadcast_level(&packet);
        }
        host.hub.synced.clear();
        game.lan = Some(host);
        for (conn, from_dim, to_dim) in seamless_dim_moves {
            game.tell_mods_changed_dimension(conn, Some(from_dim), to_dim);
        }
    }
    game.guest_packets.clear();
    game.guest_entity_events.clear();
    game.guest_player_sounds.clear();
    game.guest_level_sounds.clear();
    game.guest_cooldowns.clear();
    game.save_after_guest_turn.clear();
    game.rotation_forced = false;

    let local_ident = find_local_player_identity(game);
    let local_gs = local_ident
        .as_ref()
        .and_then(|(u, _)| snap.guests.get(u))
        .or_else(|| snap.guests.values().next());
    if let Some(gs) = local_gs {
        let local_policy = resolve_local_client_policy(game, is_scrub);
        let (local_uuid, local_name) = local_ident
            .clone()
            .unwrap_or((gs.uuid, String::new()));
        let api_details = with_active_api_plan(|p| {
            let owned_plan;
            let plan_opt = if let Some(plan) = p {
                Some(plan)
            } else if rreturn::api::has_active_rules() {
                owned_plan = ApiExecutionPlan::build(*policy, is_scrub, false, None);
                Some(&owned_plan)
            } else {
                None
            };
            plan_opt.map(|plan| {
                let (hp_act, _, _) =
                    api_player_field_actions(plan, local_uuid, Some(&local_name), true);
                let (_, _, eff_mode) =
                    api_player_inv_modes(plan, local_uuid, Some(&local_name), true);
                let custom = game.player.as_ref().and_then(|p| {
                    let ctx = rreturn::api::PlayerEvalCtx {
                        uuid: local_uuid,
                        name: &local_name,
                        is_anchor: true,
                        is_death_rollback: plan.is_death_rollback,
                        is_scrub,
                        live_dim: game.dim.id(),
                        snapshot_dim: &gs.dimension,
                        live_pos: [p.position.x, p.position.y, p.position.z],
                        snapshot_pos: gs.position,
                        live_health: p.health.health(),
                        snapshot_health: gs.health,
                        live_xp_total: game.experience.total,
                        snapshot_xp_total: gs.xp_total,
                    };
                    api_eval_player_custom(plan, &ctx)
                });
                (hp_act, eff_mode, plan.is_death_rollback, custom)
            })
        });
        let mut eff_policy = local_policy;
        if let Some((_, _, _, Some(ref cr))) = api_details {
            if let Some(v) = cr.restore_position { eff_policy.player_position = v; }
            if let Some(v) = cr.restore_motion { eff_policy.player_motion = v; }
            if let Some(v) = cr.restore_inventory { eff_policy.player_inventory = v; }
            if let Some(v) = cr.restore_ender_chest { eff_policy.player_ender_chest = v; }
            if let Some(v) = cr.restore_effects { eff_policy.player_potion_effects = v; }
            if let Some(v) = cr.restore_experience { eff_policy.player_experience = v; }
        }
        if eff_policy.player_abilities {
            game.set_mode_id(gs.game_mode);
        }
        if eff_policy.player_cooldowns {
            game.shield_cooldown = gs.shield_cooldown;
            game.cooldowns = gs.cooldowns.clone();
        }
        if let Some(p) = game.player.as_mut() {
            let live_hp_before = p.health.health();
            restore_player_motion(p, gs, &eff_policy, snap.game_time, is_scrub);
            if let Some((hp_act, _, is_death, ref custom_opt)) = api_details {
                if let Some(ov_hp) = custom_opt.as_ref().and_then(|c| c.override_health) {
                    let _ = p.set_health(ov_hp.max(1.0), false);
                } else if hp_act != rreturn::api::PlayerFieldAction::Default {
                    let target_hp = api_resolve_f32(
                        hp_act,
                        live_hp_before,
                        gs.health,
                        eff_policy.player_health,
                        is_death,
                    );
                    let _ = p.set_health(target_hp.max(1.0), false);
                }
                if let Some(ov_pos) = custom_opt.as_ref().and_then(|c| c.override_pos) {
                    let v = Vec3::new(ov_pos[0], ov_pos[1], ov_pos[2]);
                    p.position = v;
                    p.old_position = v;
                }
            }
            p.client_side = true;
        }
        if eff_policy.player_inventory {
            game.location_equipment = [
                game.inventory.get(game.selected).cloned().flatten(),
                game.offhand.clone(),
                game.armor[3].clone(),
                game.armor[2].clone(),
                game.armor[1].clone(),
                game.armor[0].clone(),
                game.equipment.get(horizon_items::equipment::BODY).cloned(),
                game.equipment
                    .get(horizon_items::equipment::SADDLE)
                    .cloned(),
            ];
            game.force_location_effects = false;
            game.apply_enchantment_attributes();
        }
        if let Some((_, ref eff_mode, _, _)) = api_details
            && !matches!(eff_mode, rreturn::api::EffectsRestoreMode::Default)
        {
            game.potions.effects.list = api_merge_potion_effects(
                eff_mode,
                &game.potions.effects.list,
                &gs.effects,
                eff_policy.player_potion_effects,
            );
            game.potions.effects.tick_count = gs.effects_tick_count;
            game.potions.effects.changes = gs.effects_changes;
            game.level.active_effects = game.potions.effects.saved();
            game.potions.applied.clear();
            game.apply_effect_status();
        } else {
            if eff_policy.player_potion_effects {
                game.potions.effects.list = gs.effects.clone();
                game.potions.effects.tick_count = gs.effects_tick_count;
                game.potions.effects.changes = gs.effects_changes;
                game.level.active_effects = game.potions.effects.saved();
            }
            if eff_policy.player_potion_effects || eff_policy.player_inventory {
                game.potions.applied.clear();
                game.apply_effect_status();
            }
        }
    }

    game.ui.death_time = 0;
    game.ui.died_at = None;
    game.ui.death_confirm = None;
    game.item_activation.reset();
    game.titles = Default::default();
    game.flash = 0;
    game.screen = super::super::Screen::Playing;
    game.boss_overlay.reset();
    if policy.server_bossbars {
        game.bosses.sent.clear();
        game.publish_boss_bars();
    }
    game.using = snap.client_using;
    game.use_duration = snap.client_use_duration;
    game.crossbow_sounds = snap.client_crossbow_sounds;
}
