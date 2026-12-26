use super::super::Game;
use super::policy::{
    OverrideValue, PlayerPolicyOverrides, PlayerProfileOverrides, RollbackPolicy,
    PLAYER_POLICY_FIELDS,
};
use super::scrub::{cancel_scrub, is_scrubbing};
use super::scrub_audio::clear_reverse_audio_cache;
use super::scrub_disk_store::{
    scrub_disk_close_world, scrub_disk_is_open, scrub_disk_open_world,
};
use super::scrub_server::{
    clear_server_scrub, init_server_scrub_from_disk, record_initial_server_tick,
};
use super::scrub_timeline::with_scrub_ring_mut;
use super::storage::{global_settings_path, world_settings_path};
use super::types::*;
use super::ui_snapshot::{is_scrub_recordable_client, resolve_ui_world_root};
use std::{collections::BTreeMap, fs, path::Path};

pub fn sync_scrub_runtime(game: &mut Game<'_>, enabled: bool) {
    let disk_on = with_state(|st| st.scrub_disk_enabled);
    if !enabled {
        if is_scrubbing() {
            cancel_scrub(game);
        }
        with_state_mut(|st| st.scrub_enabled = false);
        with_scrub_ring_mut(|r| r.clear());
        clear_server_scrub();
        clear_reverse_audio_cache();
        game.audio.capture = None;
        game.audio.record_heard = false;
    } else {
        with_state_mut(|st| st.scrub_enabled = true);
        if game.audio.capture.is_none() {
            game.audio.capture = Some(Vec::new());
        }
        game.audio.record_heard = true;
    }
    if let Some(server) = &game.integrated {
        let _ = server.call(move |srv| {
            with_state_mut(|st| {
                st.scrub_enabled = enabled;
                st.scrub_disk_enabled = disk_on;
                sync_scrub_atomics_from_state(st);
            });
            if !enabled {
                clear_server_scrub();
            } else {
                if disk_on && !scrub_disk_is_open() {
                    scrub_disk_open_world(&srv.world_root, srv.level.seed, srv.world.game_time);
                    init_server_scrub_from_disk(srv);
                }
                if !srv.world.chunks.is_empty() {
                    record_initial_server_tick(srv);
                }
            }
        });
    }
    if !enabled || !disk_on {
        scrub_disk_close_world();
    } else if !game.world.chunks.is_empty()
        && game.native_window()
        && is_scrub_recordable_client(game)
    {
        with_scrub_ring_mut(|r| {
            r.sync_disk_client_world(game);
            r.hydrate_pending_particles_if_needed(game);
        });
    }
    if enabled
        && !game.world.chunks.is_empty()
        && game.native_window()
        && is_scrub_recordable_client(game)
    {
        with_scrub_ring_mut(|r| {
            r.sync_disk_client_world(game);
            r.record_initial_tick(game);
        });
    }
}

pub fn sync_scrub_disk_runtime(game: &mut Game<'_>, disk_enabled: bool) {
    with_state_mut(|st| {
        st.scrub_disk_enabled = disk_enabled;
        sync_scrub_atomics_from_state(st);
    });
    let scrub_en = with_state(|st| st.scrub_enabled);
    if !disk_enabled || !scrub_en {
        scrub_disk_close_world();
    }
    if let Some(server) = &game.integrated {
        let _ = server.call(move |srv| {
            with_state_mut(|st| {
                st.scrub_disk_enabled = disk_enabled;
                sync_scrub_atomics_from_state(st);
            });
            if disk_enabled && scrub_en && !scrub_disk_is_open() {
                scrub_disk_open_world(&srv.world_root, srv.level.seed, srv.world.game_time);
            }
            init_server_scrub_from_disk(srv);
        });
    } else {
        if disk_enabled && scrub_en && !scrub_disk_is_open() {
            scrub_disk_open_world(&game.world_root, game.level.seed, game.world.game_time);
        }
        init_server_scrub_from_disk(game);
    }
    if game.native_window() && is_scrub_recordable_client(game) {
        with_scrub_ring_mut(|r| {
            r.sync_disk_client_world(game);
            if disk_enabled && scrub_en {
                r.hydrate_pending_particles_if_needed(game);
            }
        });
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct NestedEntitiesPolicySchema {
    presence: bool,
    dropped_items: bool,
    experience_orbs: bool,
}

impl Default for NestedEntitiesPolicySchema {
    fn default() -> Self {
        Self {
            presence: true,
            dropped_items: true,
            experience_orbs: true,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct NestedPlayersPolicySchema {
    position: bool,
    motion: bool,
    health: bool,
    hunger: bool,
    experience: bool,
    inventory: bool,
    ender_chest: bool,
    potion_effects: bool,
    cooldowns: bool,
    abilities: bool,
    recipe_book: bool,
    spawn_point: bool,
    stats: bool,
    reset_new_player_inventory: bool,
    #[serde(skip_serializing)]
    preserve_new_player_inventory: Option<bool>,
}

impl Default for NestedPlayersPolicySchema {
    fn default() -> Self {
        Self {
            position: true,
            motion: true,
            health: true,
            hunger: true,
            experience: true,
            inventory: true,
            ender_chest: true,
            potion_effects: true,
            cooldowns: true,
            abilities: true,
            recipe_book: true,
            spawn_point: true,
            stats: true,
            reset_new_player_inventory: true,
            preserve_new_player_inventory: None,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct NestedServerGlobalsSchema {
    bossbars: bool,
    forced_chunks: bool,
    world_border: bool,
    game_rules: bool,
}

impl Default for NestedServerGlobalsSchema {
    fn default() -> Self {
        Self {
            bossbars: true,
            forced_chunks: true,
            world_border: true,
            game_rules: true,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct NestedWorldPolicySchema {
    time: bool,
    weather: bool,
    raids: bool,
    dragon_fight: bool,
    scoreboard: bool,
    level_rng: bool,
    difficulty: bool,
    world_spawn: bool,
    server_globals: NestedServerGlobalsSchema,
}

impl Default for NestedWorldPolicySchema {
    fn default() -> Self {
        Self {
            time: true,
            weather: true,
            raids: true,
            dragon_fight: true,
            scoreboard: true,
            level_rng: true,
            difficulty: true,
            world_spawn: true,
            server_globals: NestedServerGlobalsSchema::default(),
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct NestedPolicySchema {
    blocks: bool,
    biomes: bool,
    block_entities: bool,
    block_ticks: bool,
    fluid_ticks: bool,
    block_events: bool,
    entities: NestedEntitiesPolicySchema,
    players: NestedPlayersPolicySchema,
    world: NestedWorldPolicySchema,
}

impl Default for NestedPolicySchema {
    fn default() -> Self {
        Self::from_policy(&RollbackPolicy::default())
    }
}

impl NestedPolicySchema {
    fn from_policy(p: &RollbackPolicy) -> Self {
        Self {
            blocks: p.blocks,
            biomes: p.biomes,
            block_entities: p.block_entities,
            block_ticks: p.block_ticks,
            fluid_ticks: p.fluid_ticks,
            block_events: p.block_events,
            entities: NestedEntitiesPolicySchema {
                presence: p.entities_presence,
                dropped_items: p.dropped_items,
                experience_orbs: p.experience_orbs,
            },
            players: NestedPlayersPolicySchema {
                position: p.player_position,
                motion: p.player_motion,
                health: p.player_health,
                hunger: p.player_hunger,
                experience: p.player_experience,
                inventory: p.player_inventory,
                ender_chest: p.player_ender_chest,
                potion_effects: p.player_potion_effects,
                cooldowns: p.player_cooldowns,
                abilities: p.player_abilities,
                recipe_book: p.player_recipe_book,
                spawn_point: p.player_spawn_point,
                stats: p.player_stats,
                reset_new_player_inventory: p.reset_new_player_inventory,
                preserve_new_player_inventory: None,
            },
            world: NestedWorldPolicySchema {
                time: p.world_time,
                weather: p.world_weather,
                raids: p.world_raids,
                dragon_fight: p.world_dragon_fight,
                scoreboard: p.world_scoreboard,
                level_rng: p.world_level_rng,
                difficulty: p.world_difficulty,
                world_spawn: p.world_spawn,
                server_globals: NestedServerGlobalsSchema {
                    bossbars: p.server_bossbars,
                    forced_chunks: p.server_forced_chunks,
                    world_border: p.server_world_border,
                    game_rules: p.server_game_rules,
                },
            },
        }
    }

    fn to_policy(&self) -> RollbackPolicy {
        let reset_newcomers = match self.players.preserve_new_player_inventory {
            Some(preserve) => !preserve,
            None => self.players.reset_new_player_inventory,
        };
        RollbackPolicy {
            blocks: self.blocks,
            biomes: self.biomes,
            block_entities: self.block_entities,
            block_ticks: self.block_ticks,
            fluid_ticks: self.fluid_ticks,
            block_events: self.block_events,
            entities_presence: self.entities.presence,
            dropped_items: self.entities.dropped_items,
            experience_orbs: self.entities.experience_orbs,
            player_position: self.players.position,
            player_motion: self.players.motion,
            player_health: self.players.health,
            player_hunger: self.players.hunger,
            player_experience: self.players.experience,
            player_inventory: self.players.inventory,
            player_ender_chest: self.players.ender_chest,
            player_potion_effects: self.players.potion_effects,
            player_cooldowns: self.players.cooldowns,
            player_abilities: self.players.abilities,
            player_recipe_book: self.players.recipe_book,
            player_spawn_point: self.players.spawn_point,
            player_stats: self.players.stats,
            reset_new_player_inventory: reset_newcomers,
            world_time: self.world.time,
            world_weather: self.world.weather,
            world_raids: self.world.raids,
            world_dragon_fight: self.world.dragon_fight,
            world_scoreboard: self.world.scoreboard,
            world_level_rng: self.world.level_rng,
            world_difficulty: self.world.difficulty,
            world_spawn: self.world.world_spawn,
            server_bossbars: self.world.server_globals.bossbars,
            server_forced_chunks: self.world.server_globals.forced_chunks,
            server_world_border: self.world.server_globals.world_border,
            server_game_rules: self.world.server_globals.game_rules,
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct CheckpointPolicySchema {
    rollback: NestedPolicySchema,
}

fn default_autosave_max_commits() -> i32 {
    10
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct AutosaveSchema {
    auto_save: bool,
    adaptive_mode: bool,
    use_random_interval: bool,
    fixed_interval_sec: i32,
    random_min_sec: i32,
    random_max_sec: i32,
    adaptive_interval_sec: i32,
    #[serde(default = "default_autosave_max_commits")]
    max_commits: i32,
}

impl Default for AutosaveSchema {
    fn default() -> Self {
        Self {
            auto_save: true,
            adaptive_mode: true,
            use_random_interval: false,
            fixed_interval_sec: 300,
            random_min_sec: 300,
            random_max_sec: 600,
            adaptive_interval_sec: 300,
            max_commits: 10,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct AdaptiveSchema {
    min_save_gap_seconds: i32,
    relax_time_seconds: i32,
    post_combat_save_percent: i32,
    save_on_boss_defeat: bool,
}

impl Default for AdaptiveSchema {
    fn default() -> Self {
        Self {
            min_save_gap_seconds: 30,
            relax_time_seconds: 5,
            post_combat_save_percent: 70,
            save_on_boss_defeat: false,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct AnchorSchema {
    mode: String,
    rotation_seconds: i32,
    rollback_cooldown_seconds: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pinned: Option<Vec<String>>,
}

impl Default for AnchorSchema {
    fn default() -> Self {
        Self {
            mode: "manual".to_owned(),
            rotation_seconds: 300,
            rollback_cooldown_seconds: 0,
            pinned: None,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct ScrubSchema {
    enabled: bool,
    disk_enabled: bool,
    history_seconds: i32,
    disk_limit_mb: i32,
    wheel_sensitivity: i32,
    reverse_audio: bool,
    show_hud: bool,
    policy: NestedPolicySchema,
}

impl Default for ScrubSchema {
    fn default() -> Self {
        Self {
            enabled: false,
            disk_enabled: false,
            history_seconds: 1200,
            disk_limit_mb: DEFAULT_SCRUB_DISK_LIMIT_MB,
            wheel_sensitivity: 15,
            reverse_audio: true,
            show_hud: true,
            policy: NestedPolicySchema::default(),
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct UiSchema {
    branch_view: bool,
    status_hud: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct DebugSchema {
    f3_loop_hitboxes: bool,
    logs: bool,
    dev_mode: bool,
}

impl Default for DebugSchema {
    fn default() -> Self {
        Self {
            f3_loop_hitboxes: true,
            logs: false,
            dev_mode: std::env::var_os("RRETURN_DEV").is_some_and(|v| v == "1" || v == "true"),
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct PlayerOverrideEntrySchema {
    name: String,
    rollback: BTreeMap<String, serde_json::Value>,
    scrub: BTreeMap<String, serde_json::Value>,
}

impl PlayerOverrideEntrySchema {
    fn from_profile(prof: &PlayerProfileOverrides) -> Self {
        let mut rollback = BTreeMap::new();
        let mut scrub = BTreeMap::new();
        for &f in PLAYER_POLICY_FIELDS {
            let rv = prof.rollback.get(f);
            if rv != OverrideValue::Global {
                rollback.insert(
                    f.to_owned(),
                    serde_json::Value::Bool(rv == OverrideValue::Allow),
                );
            }
            let sv = prof.scrub.get(f);
            if sv != OverrideValue::Global {
                scrub.insert(
                    f.to_owned(),
                    serde_json::Value::Bool(sv == OverrideValue::Allow),
                );
            }
        }
        Self {
            name: prof.name.clone(),
            rollback,
            scrub,
        }
    }

    fn to_profile(&self) -> PlayerProfileOverrides {
        let mut rollback = PlayerPolicyOverrides::default();
        for (k, v) in &self.rollback {
            if let Some(ov) = OverrideValue::from_json(v) {
                let _ = rollback.set(k, ov);
            }
        }
        let mut scrub = PlayerPolicyOverrides::default();
        for (k, v) in &self.scrub {
            if let Some(ov) = OverrideValue::from_json(v) {
                let _ = scrub.set(k, ov);
            }
        }
        PlayerProfileOverrides {
            name: self.name.clone(),
            rollback,
            scrub,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct SettingsFileSchema {
    death_rollback: bool,
    det_tnt_impulse: bool,
    #[serde(rename = "checkpointPolicy")]
    checkpoint_policy: CheckpointPolicySchema,
    autosave: AutosaveSchema,
    adaptive: AdaptiveSchema,
    anchor: AnchorSchema,
    scrub: ScrubSchema,
    #[serde(skip_serializing)]
    scrub_enabled: Option<bool>,
    ui: UiSchema,
    debug: DebugSchema,
    #[serde(rename = "playerOverrides", skip_serializing_if = "Option::is_none")]
    player_overrides: Option<BTreeMap<String, PlayerOverrideEntrySchema>>,
}

impl Default for SettingsFileSchema {
    fn default() -> Self {
        Self {
            death_rollback: true,
            det_tnt_impulse: true,
            checkpoint_policy: CheckpointPolicySchema::default(),
            autosave: AutosaveSchema::default(),
            adaptive: AdaptiveSchema::default(),
            anchor: AnchorSchema::default(),
            scrub: ScrubSchema::default(),
            scrub_enabled: None,
            ui: UiSchema::default(),
            debug: DebugSchema::default(),
            player_overrides: None,
        }
    }
}

impl SettingsFileSchema {
    fn from_state(st: &RReturnState, include_world_player_state: bool) -> Self {
        let pinned = include_world_player_state.then(|| {
            st.anchor
                .pinned
                .iter()
                .map(|u| format!("{:032x}", u))
                .collect()
        });
        let player_overrides = include_world_player_state.then(|| {
            let mut map = BTreeMap::new();
            for (&uuid, prof) in &st.player_overrides {
                if !prof.is_empty() {
                    map.insert(
                        format!("{:032x}", uuid),
                        PlayerOverrideEntrySchema::from_profile(prof),
                    );
                }
            }
            map
        });
        Self {
            death_rollback: st.death_rollback,
            det_tnt_impulse: st.det_tnt_impulse,
            checkpoint_policy: CheckpointPolicySchema {
                rollback: NestedPolicySchema::from_policy(&st.policy),
            },
            autosave: AutosaveSchema {
                auto_save: st.auto_save,
                adaptive_mode: st.adaptive_mode,
                use_random_interval: st.use_random_interval,
                fixed_interval_sec: st.fixed_interval_sec,
                random_min_sec: st.random_min_sec,
                random_max_sec: st.random_max_sec,
                adaptive_interval_sec: st.adaptive_interval_sec,
                max_commits: st.autosave_max_commits.clamp(0, 50),
            },
            adaptive: AdaptiveSchema {
                min_save_gap_seconds: st.min_save_gap_sec,
                relax_time_seconds: st.relax_time_sec,
                post_combat_save_percent: st.post_combat_save_pct,
                save_on_boss_defeat: st.save_on_boss_defeat,
            },
            anchor: AnchorSchema {
                mode: st.anchor.mode.id().to_owned(),
                rotation_seconds: st.anchor.rotation_seconds,
                rollback_cooldown_seconds: st.anchor.rollback_cooldown_seconds,
                pinned,
            },
            scrub: ScrubSchema {
                enabled: st.scrub_enabled,
                disk_enabled: st.scrub_disk_enabled,
                history_seconds: st.scrub_history_seconds,
                disk_limit_mb: st.scrub_disk_limit_mb,
                wheel_sensitivity: st.scrub_wheel_sensitivity,
                reverse_audio: st.scrub_reverse_audio,
                show_hud: st.scrub_show_hud,
                policy: NestedPolicySchema::from_policy(&st.scrub_policy),
            },
            scrub_enabled: None,
            ui: UiSchema {
                branch_view: st.slots_branch_view,
                status_hud: st.status_hud,
            },
            debug: DebugSchema {
                f3_loop_hitboxes: st.f3_loop_hitboxes,
                logs: st.logs,
                dev_mode: st.dev_mode,
            },
            player_overrides,
        }
    }

    fn apply_to_state(&self, st: &mut RReturnState, include_world_player_state: bool) {
        st.death_rollback = self.death_rollback;
        st.det_tnt_impulse = self.det_tnt_impulse;
        st.policy = self.checkpoint_policy.rollback.to_policy();
        st.auto_save = self.autosave.auto_save;
        st.adaptive_mode = self.autosave.adaptive_mode;
        st.use_random_interval = self.autosave.use_random_interval;
        st.fixed_interval_sec = self.autosave.fixed_interval_sec.max(5);
        st.current_interval_ticks = i64::from(st.fixed_interval_sec) * 20;
        st.random_min_sec = self.autosave.random_min_sec.max(5);
        st.random_max_sec = self.autosave.random_max_sec.max(st.random_min_sec + 1);
        st.adaptive_interval_sec = self.autosave.adaptive_interval_sec.max(60);
        st.autosave_max_commits = self.autosave.max_commits.clamp(0, 50);
        st.min_save_gap_sec = self.adaptive.min_save_gap_seconds.max(5);
        st.relax_time_sec = self.adaptive.relax_time_seconds.max(1);
        st.post_combat_save_pct = self.adaptive.post_combat_save_percent.clamp(0, 100);
        st.save_on_boss_defeat = self.adaptive.save_on_boss_defeat;
        st.anchor.mode = AnchorMode::by_id(&self.anchor.mode);
        st.anchor.rotation_seconds = self.anchor.rotation_seconds.max(10);
        st.anchor.rollback_cooldown_seconds = self.anchor.rollback_cooldown_seconds.max(0);
        if include_world_player_state
            && let Some(pins) = &self.anchor.pinned
        {
            st.anchor.pinned = pins
                .iter()
                .filter_map(|s| u128::from_str_radix(s.trim(), 16).ok())
                .collect();
        }
        st.scrub_enabled = self.scrub_enabled.unwrap_or(self.scrub.enabled);
        st.scrub_disk_enabled = self.scrub.disk_enabled;
        st.scrub_history_seconds = self.scrub.history_seconds.clamp(30, 1200);
        st.scrub_disk_limit_mb = self.scrub.disk_limit_mb.clamp(256, 32768);
        st.scrub_wheel_sensitivity = self.scrub.wheel_sensitivity.clamp(5, 40);
        st.scrub_reverse_audio = self.scrub.reverse_audio;
        st.scrub_show_hud = self.scrub.show_hud;
        st.scrub_policy = self.scrub.policy.to_policy();
        st.slots_branch_view = self.ui.branch_view;
        st.status_hud = self.ui.status_hud;
        st.f3_loop_hitboxes = self.debug.f3_loop_hitboxes;
        st.logs = self.debug.logs;
        st.dev_mode = self.debug.dev_mode;
        if include_world_player_state
            && let Some(po) = &self.player_overrides
        {
            st.player_overrides.clear();
            for (uuid_str, entry) in po {
                let clean_hex = uuid_str.trim().replace('-', "");
                let Ok(uuid) = u128::from_str_radix(&clean_hex, 16) else {
                    continue;
                };
                let profile = entry.to_profile();
                if !profile.is_empty() {
                    st.player_overrides.insert(uuid, profile);
                }
            }
        }
    }
}

fn write_settings_atomic(path: &Path, schema: &SettingsFileSchema) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let _ = fs::create_dir_all(parent);
    let Ok(bytes) = serde_json::to_vec_pretty(schema) else {
        return false;
    };
    let tmp_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map_or_else(|| ".settings.json.tmp".to_owned(), |n| format!(".{n}.tmp"));
    let tmp = parent.join(tmp_name);
    if fs::write(&tmp, &bytes).is_ok() {
        return fs::rename(&tmp, path).is_ok();
    }
    false
}

pub fn copy_configurable_settings(
    dst: &mut RReturnState,
    src: &RReturnState,
    include_world_player_state: bool,
) {
    dst.death_rollback = src.death_rollback;
    dst.det_tnt_impulse = src.det_tnt_impulse;
    dst.auto_save = src.auto_save;
    dst.adaptive_mode = src.adaptive_mode;
    dst.use_random_interval = src.use_random_interval;
    dst.fixed_interval_sec = src.fixed_interval_sec;
    dst.current_interval_ticks = i64::from(dst.fixed_interval_sec.max(5)) * 20;
    dst.random_min_sec = src.random_min_sec;
    dst.random_max_sec = src.random_max_sec;
    dst.adaptive_interval_sec = src.adaptive_interval_sec;
    dst.autosave_max_commits = src.autosave_max_commits.clamp(0, 50);
    dst.min_save_gap_sec = src.min_save_gap_sec;
    dst.relax_time_sec = src.relax_time_sec;
    dst.post_combat_save_pct = src.post_combat_save_pct;
    dst.save_on_boss_defeat = src.save_on_boss_defeat;
    dst.logs = src.logs;
    dst.f3_loop_hitboxes = src.f3_loop_hitboxes;
    dst.dev_mode = src.dev_mode;
    dst.scrub_enabled = src.scrub_enabled;
    dst.scrub_disk_enabled = src.scrub_disk_enabled;
    dst.scrub_history_seconds = src.scrub_history_seconds;
    dst.scrub_disk_limit_mb = src.scrub_disk_limit_mb;
    dst.scrub_wheel_sensitivity = src.scrub_wheel_sensitivity;
    dst.scrub_reverse_audio = src.scrub_reverse_audio;
    dst.scrub_show_hud = src.scrub_show_hud;
    dst.slots_branch_view = src.slots_branch_view;
    dst.status_hud = src.status_hud;
    dst.policy = src.policy;
    dst.scrub_policy = src.scrub_policy;
    dst.anchor.mode = src.anchor.mode;
    dst.anchor.rotation_seconds = src.anchor.rotation_seconds;
    dst.anchor.rollback_cooldown_seconds = src.anchor.rollback_cooldown_seconds;
    if include_world_player_state {
        dst.anchor.pinned = src.anchor.pinned.clone();
        dst.player_overrides = src.player_overrides.clone();
    } else {
        dst.anchor.pinned.clear();
        dst.player_overrides.clear();
    }
}

fn read_settings_file_into_state(
    path: &Path,
    include_world_player_state: bool,
) -> Option<RReturnState> {
    let text = fs::read_to_string(path).ok()?;
    let schema = serde_json::from_str::<SettingsFileSchema>(&text).ok()?;
    let mut loaded = RReturnState::default();
    schema.apply_to_state(&mut loaded, include_world_player_state);
    if std::env::var_os("RRETURN_DEV").is_some_and(|v| v == "1" || v == "true") {
        loaded.dev_mode = true;
    }
    Some(loaded)
}

pub fn load_global_settings() {
    let loaded = read_settings_file_into_state(&global_settings_path(), false).unwrap_or_default();
    with_global_state_mut(|g| {
        copy_configurable_settings(g, &loaded, false);
    });
}

pub fn save_global_settings() {
    let schema = with_global_state(|g| SettingsFileSchema::from_state(g, false));
    let _ = write_settings_atomic(&global_settings_path(), &schema);
}

pub fn load_saved_settings(game: &Game<'_>) {
    let global_defaults =
        read_settings_file_into_state(&global_settings_path(), false).unwrap_or_default();
    with_global_state_mut(|g| {
        copy_configurable_settings(g, &global_defaults, false);
    });

    let world_root = resolve_ui_world_root(&game.world_root);
    if !world_root.as_os_str().is_empty() {
        let wpath = world_settings_path(&world_root);
        if let Some(world_loaded) = read_settings_file_into_state(&wpath, true) {
            with_state_mut(|st| {
                copy_configurable_settings(st, &world_loaded, true);
                sync_scrub_atomics_from_state(st);
            });
        } else {
            let initial_schema = with_state_mut(|st| {
                copy_configurable_settings(st, &global_defaults, false);
                sync_scrub_atomics_from_state(st);
                SettingsFileSchema::from_state(st, true)
            });
            let _ = write_settings_atomic(&wpath, &initial_schema);
        }
    } else {
        with_state_mut(|st| {
            copy_configurable_settings(st, &global_defaults, false);
            sync_scrub_atomics_from_state(st);
        });
    }

    if !with_state(|st| st.scrub_enabled) {
        with_scrub_ring_mut(|r| r.clear());
        clear_server_scrub();
        clear_reverse_audio_cache();
    }
}

pub fn save_current_settings(game: &Game<'_>) {
    let schema = with_state(|st| {
        sync_scrub_atomics_from_state(st);
        SettingsFileSchema::from_state(st, true)
    });

    let world_root = resolve_ui_world_root(&game.world_root);
    if !world_root.as_os_str().is_empty() {
        let _ = write_settings_atomic(&world_settings_path(&world_root), &schema);
    } else {
        let _ = write_settings_atomic(&global_settings_path(), &schema);
    }
}