use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

const RUNTIME_FILES: &[&str] = &[
    "core/types.rs",
    "core/policy.rs",
    "persistence/det_rng.rs",
    "persistence/det_tnt_rng.rs",
    "persistence/mob_disk_extra.rs",
    "persistence/mob_disk_brains.rs",
    "persistence/mob_disk_codec.rs",
    "persistence/snapshot_mob_ai.rs",
    "persistence/snapshot_mob_extra.rs",
    "core/snapshots.rs",
    "restore/ui_snapshot.rs",
    "restore/ui_snapshot_chat.rs",
    "restore/ui_snapshot_menus.rs",
    "restore/ui_snapshot_restore.rs",
    "persistence/rrbin.rs",
    "persistence/rrbin_de.rs",
    "persistence/rrbin_files.rs",
    "persistence/disk_schema.rs",
    "persistence/disk_schema_entities.rs",
    "core/benchmark.rs",
    "core/adaptive.rs",
    "persistence/capture.rs",
    "persistence/capture_parked.rs",
    "persistence/capture_timeline.rs",
    "persistence/storage.rs",
    "persistence/persistence.rs",
    "persistence/disk_persist.rs",
    "persistence/load_disk.rs",
    "persistence/hydration_chunks.rs",
    "persistence/hydration_entities.rs",
    "persistence/hydration.rs",
    "restore/restore_level_chunks.rs",
    "restore/restore_level_state.rs",
    "restore/restore_level.rs",
    "restore/restore_players.rs",
    "restore/restore_remote_guests.rs",
    "restore/restore_client.rs",
    "restore/restore_streaming.rs",
    "restore/restore.rs",
    "core/telemetry.rs",
    "core/commands_vcs.rs",
    "core/commands_admin.rs",
    "core/commands_scrub.rs",
    "core/commands.rs",
    "core/ui.rs",
    "settings/settings_catalog.rs",
    "settings/settings_ui_draw.rs",
    "core/status_hud.rs",
    "settings/settings_ui_icons.rs",
    "settings/slot_thumbs.rs",
    "settings/settings_ui_tabs.rs",
    "settings/settings_ui_players.rs",
    "settings/settings_ui_branch_ops.rs",
    "settings/settings_ui_slots.rs",
    "settings/settings_ui_branches.rs",
    "settings/settings_ui_state.rs",
    "settings/settings_ui.rs",
    "settings/settings_ui_input.rs",
    "core/tracker.rs",
    "scrub/timeline/rrtl.rs",
    "scrub/timeline/rrtl_client.rs",
    "scrub/timeline/rrtl_mob_patches.rs",
    "scrub/timeline/rrtl_legacy.rs",
    "scrub/preview/scrub_audio.rs",
    "scrub/preview/scrub_continuity.rs",
    "scrub/preview/scrub_continuity_apply.rs",
    "scrub/timeline/scrub_timeline_types.rs",
    "scrub/timeline/scrub_timeline.rs",
    "scrub/timeline/scrub_timeline_deltas.rs",
    "scrub/timeline/scrub_timeline_record.rs",
    "scrub/timeline/scrub_timeline_record_entities.rs",
    "scrub/timeline/scrub_timeline_seek.rs",
    "scrub/timeline/scrub_timeline_seal.rs",
    "scrub/server/scrub_server_types.rs",
    "scrub/server/scrub_server_journal.rs",
    "scrub/server/scrub_server_cow.rs",
    "scrub/server/scrub_server_cow_diffs.rs",
    "scrub/server/scrub_server_entity_cow.rs",
    "scrub/server/scrub_server_diff.rs",
    "scrub/server/scrub_server_parked.rs",
    "scrub/server/scrub_server.rs",
    "scrub/server/scrub_server_replay.rs",
    "scrub/server/scrub_server_seal_items.rs",
    "scrub/server/scrub_server_seal_header.rs",
    "scrub/server/scrub_server_seal.rs",
    "scrub/server/scrub_server_runtime.rs",
    "scrub/preview/scrub_spline.rs",
    "scrub/preview/scrub_visual_fx.rs",
    "scrub/preview/scrub_interpolate.rs",
    "scrub/preview/scrub_interpolate_entities.rs",
    "scrub/preview/scrub_interpolate_world.rs",
    "scrub/session/scrub_hud.rs",
    "scrub/session/scrub_anchor.rs",
    "scrub/session/scrub_playback.rs",
    "scrub/session/scrub.rs",
    "scrub/session/scrub_perf.rs",
    "scrub/session/scrub_perf_report.rs",
    "scrub/disk/scrub_disk_types.rs",
    "scrub/disk/scrub_disk_server_types.rs",
    "scrub/disk/scrub_disk_codec.rs",
    "scrub/disk/scrub_disk_blobs.rs",
    "scrub/disk/scrub_disk_client_codec.rs",
    "scrub/disk/scrub_disk_client_encode.rs",
    "scrub/disk/scrub_disk_client_decode.rs",
    "scrub/disk/scrub_disk_pools_codec.rs",
    "scrub/disk/scrub_disk_server_entities.rs",
    "scrub/disk/scrub_disk_server_unloaded.rs",
    "scrub/disk/scrub_disk_server_level_codec.rs",
    "scrub/disk/scrub_disk_server_level_decode.rs",
    "scrub/disk/scrub_disk_server_codec.rs",
    "scrub/disk/scrub_disk_server_decode.rs",
    "scrub/disk/scrub_disk_server_segments.rs",
    "scrub/disk/scrub_disk_store.rs",
    "scrub/disk/scrub_disk_workers.rs",
    "scrub/disk/scrub_disk_lru.rs",
    "api/api_nbt_conv.rs",
    "api/api_eval.rs",
    "api/api_custom_state.rs",
    "api/api_selective_globals.rs",
    "api/api_selective_blocks.rs",
    "api/api_selective_entities.rs",
    "api/api_selective_entities_mobs.rs",
    "api/api_selective_entities_world.rs",
    "api/api_selective_players.rs",
    "api/api_bridge.rs",
    "api/api_actions.rs",
    "api/api_commands_json.rs",
    "api/api_commands.rs",
    "core/hooks_hotkeys.rs",
    "core/hooks.rs",
    "core/hooks_input.rs",
];

fn main() {
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=horizon-mod.toml");
    println!("cargo:rerun-if-changed=LICENSE");
    println!("cargo:rerun-if-changed=src/runtime");
    println!("cargo:rerun-if-changed=src/ext");
    println!("cargo:rerun-if-changed=src/hooks");
    println!("cargo:rerun-if-changed=assets/rreturn/lang/en_us.json");
    println!("cargo:rerun-if-changed=assets/rreturn/lang/ru_ru.json");
    println!("cargo:rerun-if-changed=tools/build/package.py");
    for file_name in RUNTIME_FILES {
        println!("cargo:rerun-if-changed=src/runtime/{file_name}");
    }

    assemble_runtime(Path::new("src"));

    let target_dir = resolve_target_dir();
    run_packager(&target_dir);

    println!("cargo:rerun-if-changed=src/runtime.rs");
    let hmod_path = target_dir.join(format!("rreturn-{}.hmod", env!("CARGO_PKG_VERSION")));
    println!("cargo:rerun-if-changed={}", hmod_path.display());
}

fn write_if_changed(dst: &Path, content: &[u8]) {
    if let Ok(current) = fs::read(dst)
        && current == content
    {
        return;
    }
    if let Some(parent) = dst.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(dst, content).unwrap_or_else(|e| panic!("Could not write {}: {e}", dst.display()));
}

fn assemble_runtime(src_dir: &Path) {
    let runtime_dir = src_dir.join("runtime");
    if !runtime_dir.is_dir() {
        return;
    }

    let header = r#"use super::super::{
    Dim, ExperienceOrb, FallingBlock, Game, ItemEntity, Mob, Screen,
    chat::{ChatDraft, WorldClock},
    combat::PlayerCredit,
    commands::OtherEntity,
    dispenser,
    dragon::{Breath, Crystal, Dragon},
    fangs::Fangs,
    fishing,
    game_mode::mode_from_id,
    lan::LanHost,
    machines::HopperState,
    persist::PassengerSlot,
    potions::{potion_cloud_from_nbt, potion_cloud_to_nbt},
};
use horizon_gameplay::{
    boats::{Boat, Status as BoatStatus},
    fireworks::Rocket,
    minecarts::{CartKind, Minecart, CART_KEY_Y},
    tnt::PrimedTnt,
    trident::ThrownTrident,
};
use mod_api::{KeyAction, WorldPhase};
use crate::game::books::rreturn_books::{BookScreenSnapshot, BooksExt};
use crate::game::command_blocks::rreturn_command_blocks::{CommandBlockUiSnapshot, CommandBlocksExt};
use crate::game::dragon::rreturn_dragon::{DragonExt, FightExt};
use crate::game::end::rreturn_end::EndExt;
use crate::game::fishing::rreturn_fishing::{GameFishingExt, HookExt};
use crate::game::lan_menus::rreturn_lan_menus::LanMenusExt;
use crate::game::mount_menu::rreturn_mount_menu::{MountMenuExt, MountMenuSnapshot};
use crate::game::ordered_tick::rreturn_ordered::{OrderedExt, OrderedStateSnapshot};
use crate::game::persist::rreturn_persist::PersistDetExt;
use crate::game::perspective::rreturn_perspective::PerspectiveExt;
use crate::game::fangs::rreturn_fangs::rreturn_build_fangs;
use crate::game::hand::rreturn_hand::{ClientHandContinuitySnapshot, HandExt};
use crate::game::lan_actions::rreturn_lan_play::{GuestPlayContinuitySnapshot, LanPlayExt};
use crate::game::lightning::rreturn_lightning::{BoltVisualSnapshot, LightningExt};
use crate::game::pickups::rreturn_pickups::{
    PickupVisualSnapshot, PickupsExt, TakenVisualSnapshot,
};
use crate::game::pointer_capture::rreturn_pointer_capture::PointerCaptureExt;
use crate::game::potions::rreturn_potions::{
    DiskPotionVictim, DiskThrownPotion, PotionStateExt, ThrownPotionsSnapshot,
    potion_victims_from_disk, potion_victims_to_disk,
};
use crate::game::raids::rreturn_raids::{
    RaidRuntimeSnapshot, RaidsExt, VillageSiegeSnapshot, capture_raiding_runtime,
};
use crate::game::recipe_book::rreturn_recipe_book::{RecipeBookExt, RecipeUiSnapshot};
use crate::game::remote::rreturn_remote::{
    ClientDimVisualState, GameRemoteContainerExt, RemoteExt, RemoteMiningSnapshot,
};
use crate::game::sculk::rreturn_sculk::{SculkExt, SculkRuntimeSnapshot};
use crate::game::screenshot_writer::rreturn_thumb::{
    rreturn_decode_png_rgba, rreturn_encode_png_rgba, ThumbExt,
};
use crate::game::sign_edit::rreturn_sign_edit::{SignEditExt, SignEditorSnapshot};
use crate::game::stations::rreturn_stations::{
    MerchantOfferSnapshot, MerchantUiSnapshot, StationUiSnapshot, StationsExt,
};
use crate::game::stats::rreturn_stats::StatsExt;
use crate::game::wandering_trader::rreturn_trader::WanderingTraderExt;
use crate::game::natural_spawning::rreturn_spawn_scratch::SpawnScratchExt;
use horizon_mod_runtime::attachments::{Attachments, ResidentAttachments};
use horizon_client::{
    advancements::Progress,
    arrows::ArrowState,
    attack_strength::AttackStrength,
    biome::Biomes,
    block_entity_anim::{
        Bell, BlockEntityAnims, ChestLid, Conduit, EnchantingBook, EndGateway, PotWobble,
        Shulker, ShulkerStatus, Skull, WobbleStyle,
    },
    blocks::{BlockFacts, Fluid},
    boss_overlay::{self, BossOverlay},
    bossbar::BossBars,
    camera::AvatarBob,
    chat::{self, ChatSource},
    chunk_map::ChunkMembershipDelta,
    chunk::{block_strategy, Chunk, ColumnLayout, LevelShape, Light, Section, BIOME_STRATEGY},
    command_storage::CommandStorage,
    containers::BlockEntity,
    cooldowns::Cooldowns,
    effects::{EffectInstance, PlayerEffects, SavedEffect},
    entities::{ArmorStand, Cushion, Experience, ItemFrame, Painting},
    entity_nbt::{self, mob_from_nbt_remote, mob_from_nbt_with_random},
    falling_block::Damage as FallingDamage,
    fast_hash::{FxHashMap, FxHashSet},
    first_person::{
        Clicks, Destroying, Hand, HandHeights, HandSway, SwingAnimation, SwingDescription,
        SwingState,
    },
    game_mode_switcher::GameModeSwitcher,
    gamerules::GameRules,
    hud::{HudAtlas, HudBatch, rgba},
    hud_overlays::Titles,
    item_activation::ItemActivation,
    items::ItemStack,
    join_seq::{JoinList, ListStamp, ResidentList},
    screen_effects::ScreenEffects,
    keybinds,
    lan::{abilities::PlayerAbilities, guest::SavedBody},
    lang,
    mobs::{animal_brain, armadillo, bee, villager_brain, warden, Species, Who},
    mod_list::ModList,
    nether_portal::{PortalState, Process as PortalProcess},
    particles::{Particle, ParticleOptions, ParticleType},
    projectiles::{Projectile, ProjectileKind, thrown_type},
    raid::Raids,
    random_sequences::RandomSequences,
    recipe_book::Settings as RecipeBookSettings,
    save::{
        block_entity_encode, decode_block_entity, decode_block_entity_for_block, dimension_dir,
        insecure_uuid, item_from_nbt, item_to_nbt, read_dat, write_dat, Level, SaveDir,
        SaveTables,
    },
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    stopwatches::Stopwatches,
    tab_list,
    text::Text,
    world::{DirtySections, HealthRules, Weather},
    worldborder::WorldBorder,
};
use horizon_core::{
    biome::{obfuscate_seed, BiomeZoom},
    geometry::{Direction, Vec3},
    nbt::{self, Compound, JavaString, Limits as NbtLimits, Tag},
    paletted::PalettedContainer,
    position::{BlockPos, ChunkPos},
    random::{EntityRandom, LegacyRandom, LevelRandom, RandomSource},
    ticks::{ChunkTicks, SavedTick, ScheduledTick, TickPriority, TickTypeId},
};
use horizon_world::food::Difficulty;
use horizon_protocol::{
    packets::{
        play::{self, BossAction, BossEvent, Clientbound as C},
        recipes,
    },
    text::literal,
};
use horizon_world::registry::BlockRegistry;
use horizon_world::{
    compression::Compression,
    ground_support::GroundState,
    level::{BlockEventData, BlockId, MovingPiston, Ticks},
    piston_shape::MovingPistonState,
    registry::BlockStateId,
};
use rreturn::api as rr_api;
use rreturn::vcs as rr_vcs;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Cursor, Read, Seek, SeekFrom, Write},
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, AtomicUsize, Ordering},
        mpsc, Arc, Condvar, Mutex, OnceLock, RwLock,
    },
    time::{Duration, Instant},
};
"#;

    let mut out = String::from(header);
    let en_json = fs::read_to_string("assets/rreturn/lang/en_us.json")
        .expect("Could not read assets/rreturn/lang/en_us.json");
    let ru_json = fs::read_to_string("assets/rreturn/lang/ru_ru.json")
        .expect("Could not read assets/rreturn/lang/ru_ru.json");
    let en_entries = parse_flat_json_str_map(&en_json, "assets/rreturn/lang/en_us.json");
    let ru_entries = parse_flat_json_str_map(&ru_json, "assets/rreturn/lang/ru_ru.json");
    emit_lang_lookup_fn(&mut out, "lookup_lang_en", &en_entries);
    emit_lang_lookup_fn(&mut out, "lookup_lang_ru", &ru_entries);

    for file_name in RUNTIME_FILES {
        let path = runtime_dir.join(file_name);
        let content = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("Could not read {}: {e}", path.display()));

        out.push('\n');

        let mut in_use_block = false;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("use super::")
                || trimmed.starts_with("use horizon_")
                || trimmed.starts_with("use std::")
                || trimmed.starts_with("use rreturn::")
            {
                if trimmed.ends_with(';') {
                    continue;
                } else {
                    in_use_block = true;
                    continue;
                }
            }
            if in_use_block {
                if trimmed.ends_with(';') {
                    in_use_block = false;
                }
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
    }

    let target = src_dir.join("runtime.rs");
    write_if_changed(&target, out.as_bytes());
}

fn emit_lang_lookup_fn(out: &mut String, fn_name: &str, entries: &[(String, String)]) {
    out.push_str(&format!(
        "\npub fn {fn_name}(key: &str) -> Option<&'static str> {{\n    match key {{\n"
    ));
    for (k, v) in entries {
        out.push_str(&format!("        {k:?} => Some({v:?}),\n"));
    }
    out.push_str("        _ => None,\n    }\n}\n");
}

fn parse_flat_json_str_map(src: &str, label: &str) -> Vec<(String, String)> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let skip_ws = |idx: &mut usize| {
        while *idx < bytes.len() && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
    };
    let parse_str = |idx: &mut usize| -> String {
        assert!(
            *idx < bytes.len() && bytes[*idx] == b'"',
            "Expected '\"' in {label} at byte {idx}"
        );
        *idx += 1;
        let mut s = String::new();
        while *idx < bytes.len() {
            let b = bytes[*idx];
            if b == b'"' {
                *idx += 1;
                return s;
            }
            if b == b'\\' {
                *idx += 1;
                assert!(*idx < bytes.len(), "Unexpected EOF in escape in {label}");
                match bytes[*idx] {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'/' => s.push('/'),
                    b'b' => s.push('\u{0008}'),
                    b'f' => s.push('\u{000C}'),
                    b'n' => s.push('\n'),
                    b'r' => s.push('\r'),
                    b't' => s.push('\t'),
                    b'u' => {
                        let hex = std::str::from_utf8(&bytes[*idx + 1..*idx + 5])
                            .unwrap_or_else(|_| panic!("Invalid unicode escape in {label}"));
                        let code = u32::from_str_radix(hex, 16)
                            .unwrap_or_else(|_| panic!("Invalid hex escape in {label}"));
                        s.push(char::from_u32(code).expect("Invalid char codepoint"));
                        *idx += 4;
                    }
                    other => panic!("Unsupported escape \\{} in {label}", other as char),
                }
                *idx += 1;
            } else {
                let ch = src[*idx..].chars().next().expect("Invalid UTF-8");
                s.push(ch);
                *idx += ch.len_utf8();
            }
        }
        panic!("Unterminated string in {label}");
    };

    skip_ws(&mut i);
    assert!(
        i < bytes.len() && bytes[i] == b'{',
        "Expected '{{' at start of {label}"
    );
    i += 1;
    let mut out = Vec::new();
    loop {
        skip_ws(&mut i);
        assert!(i < bytes.len(), "Unexpected EOF in {label}");
        if bytes[i] == b'}' {
            break;
        }
        let key = parse_str(&mut i);
        skip_ws(&mut i);
        assert!(
            i < bytes.len() && bytes[i] == b':',
            "Expected ':' after key {key} in {label}"
        );
        i += 1;
        skip_ws(&mut i);
        let val = parse_str(&mut i);
        out.push((key, val));
        skip_ws(&mut i);
        if i < bytes.len() && bytes[i] == b',' {
            i += 1;
        }
    }
    out
}

fn resolve_target_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(out_dir) = std::env::var_os("OUT_DIR") {
        let out = PathBuf::from(out_dir);
        if let Some(profile_dir) = out
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            && let Some(maybe_target) = profile_dir.parent()
        {
            if let Ok(triple) = std::env::var("TARGET")
                && maybe_target.file_name().and_then(|n| n.to_str()) == Some(triple.as_str())
                && let Some(parent) = maybe_target.parent()
            {
                return parent.to_path_buf();
            }
            return maybe_target.to_path_buf();
        }
    }
    PathBuf::from("target")
}

fn run_packager(target_dir: &Path) {
    let script = Path::new("tools").join("build").join("package.py");
    let mut last_err = None;
    for bin in ["python3", "python"] {
        match Command::new(bin)
            .arg(&script)
            .arg("--skip-check")
            .arg("--quiet")
            .arg("--target-dir")
            .arg(target_dir)
            .status()
        {
            Ok(status) => {
                if !status.success() {
                    panic!("{} {} failed with {}", bin, script.display(), status);
                }
                return;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                last_err = Some(err);
            }
            Err(err) => {
                panic!("Failed to execute {} {}: {err}", bin, script.display());
            }
        }
    }
    panic!(
        "Could not find python3 or python to run {}: {:?}",
        script.display(),
        last_err
    );
}
