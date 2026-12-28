import argparse
from concurrent.futures import ThreadPoolExecutor
import os
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from tools.e2e.rreturn_harness import RReturnHarness, purge_test_worlds_on_disk
from tools.e2e.tests.world.test_chunks import test_1_unloaded_chunks
from tools.e2e.tests.world.test_explosions import (
    test_2_tnt_explosion_rollback,
    test_3_tnt_future_chain_isolation,
    test_130_mass_tnt_fill_11x11_chain_determinism,
    test_156_tnt_impulse_determinism,
)
from tools.e2e.tests.mobs.test_vehicles import (
    test_4_fishing_bobber_preservation,
    test_5_boat_mount_rollback,
    test_16_flying_arrow_projectile,
    test_45_fishing_bobber_unheld_rod_rollback,
)
from tools.e2e.tests.mobs.test_mob_spawn_determinism import (
    test_134_mob_creation_rng_and_uuid_determinism,
    test_135_trial_spawner_creaking_and_raid_determinism,
    test_136_custom_spawner_schedules_rollback_determinism,
    test_166_mob_determinism_light_path_and_chunk_walk,
)
from tools.e2e.tests.mobs.test_mobs_ai import (
    test_6_remote_chunks_mob_cleanup,
    test_7_villager_ai_determinism,
    test_8_spawner_determinism,
    test_42_sheep_sheared_and_color_rollback,
)
from tools.e2e.tests.gameplay.test_death_rewind import (
    test_9_return_by_death_fatal_fall,
    test_10_multiple_fall_cycles,
    test_18_drowning_and_damage_after_rewind,
    test_43_potion_effects_cleared_on_rollback,
    test_116_death_rollback_toggle,
)
from tools.e2e.tests.gameplay.test_slots import (
    test_11_slots_branching,
    test_41_disk_checkpoint_reopen_and_rollback,
    test_44_disk_checkpoint_singleplayer_uuid_fallback,
    test_124_disk_checkpoint_reopen_entity_type_client_sync,
    test_155_fast_cow_hot_rollback_and_rrch_cold_load,
    test_157_slots_ui_management_and_screenshots,
    test_165_chunk_unload_disk_rollback_fast_and_exact,
)
from tools.e2e.tests.gameplay.test_policies import test_12_policy_selective_inventory
from tools.e2e.tests.gameplay.test_mod_api import (
    test_160_api_status_plan_slots_and_selective_blocks_and_be,
    test_161_api_selective_entities_and_overrides,
    test_162_api_selective_player_and_globals,
    test_163_api_scrub_cli_and_scrub_only_rules,
)
from tools.e2e.tests.gameplay.test_containers import (
    test_14_chest_container_rollback,
    test_15_piston_redstone_machine,
)
from tools.e2e.tests.world.test_dimensions import test_17_end_dragon_bossbar_rollback
from tools.e2e.tests.mobs.test_ai_telemetry import test_13_ai_json_telemetry
from tools.e2e.tests.world.test_world_rules import (
    test_19_tick_rate_and_freeze_rollback,
    test_20_world_spawn_and_difficulty_lock,
    test_21_schedule_function_cancellation,
    test_22_fillbiome_rollback,
    test_23_weather_and_thunder_rollback,
)
from tools.e2e.tests.ui.test_settings_ui import (
    test_105_dev_mode_chat_filtering,
    test_106_logs_directory_structure,
    test_111_settings_ui_toggles_search_and_persistence,
    test_115_rreturn_menu_icons_and_per_player_overrides,
    test_118_mods_global_vs_world_settings,
    test_127_ui_polish_boss_default_players_heads_and_modes,
    test_164_operation_status_hud_badge_and_toggle,
)
from tools.e2e.tests.ui.test_ui_menus import (
    test_112_scrub_blocks_chat_and_hud_controls,
    test_113_checkpoint_inside_creative_chat_and_containers,
    test_114_text_focus_ctrl_u_and_reversible_ui_scrub,
    test_119_crafting_table_scrub_and_post_rollback_interaction,
    test_120_scrub_furnace_cooking_progress_client_sync,
    test_121_scrub_creative_survival_hud_mode_and_xp_transitions,
    test_122_scrub_f3_f4_gamemode_switcher_display,
)
from tools.e2e.tests.ui.test_ui_input_chat import (
    test_125_chat_history_rollback_and_scrub,
    test_126_sign_edit_wheel_and_scrub_hud_drag_lock,
    test_131_f5_perspective_save_rollback_and_scrub,
    test_132_creative_hotbar_direct_place_clears_hand_on_scrub,
    test_133_virtual_cursor_scrub_and_commit_warp,
)
from tools.e2e.tests.ui.test_ui_camera_world import (
    test_137_scrub_commit_camera_turn_and_world_load_gate,
    test_138_scrub_commit_chunk_streaming_and_no_lod_holes,
    test_139_scrub_nether_portal_to_overworld_lighting_and_seamless,
    test_150_villager_trading_ui_scrub_and_rollback,
)
from tools.e2e.tests.world.test_portals import (
    test_24_nether_portal_cold_chunk,
    test_25_flying_ender_pearl_discard,
    test_26_portal_processor_cooldown,
    test_27_end_credits_respawn_safety,
    test_46_nether_portal_creative_rollback_and_reenter,
)
from tools.e2e.tests.mobs.test_mobs_advanced import (
    test_28_shoulder_parrots_rollback,
    test_29_neutral_mob_anger_reset,
    test_30_leash_distance_preservation,
    test_31_slime_jump_delay_determinism,
    test_32_sleeping_villager_day_schedule,
)
from tools.e2e.tests.gameplay.test_containers_advanced import (
    test_33_furnace_cook_and_burn_time,
    test_34_hopper_transfer_cooldown,
    test_35_item_frame_duplication_safety,
    test_36_creative_cursor_item_retention,
)
from tools.e2e.tests.world.test_determinism_advanced import (
    test_37_raid_determinism_and_coords,
    test_38_chest_loot_table_determinism,
    test_39_explored_map_fog_of_war,
    test_40_subchunk_palette_expansion_bounds,
)
from tools.e2e.tests.bugs.test_bugs_player import (
    test_49_thrown_potion_cloud_preservation,
    test_51_powder_snow_ticks_frozen_preservation,
    test_52_gui_closure_verification,
    test_56_singleplayer_shield_cooldown_restoration,
    test_57_fall_flying_elytra_mode_restoration,
    test_58_using_item_interruption_on_rollback,
    test_61_poison_effect_recovery_after_expiry,
    test_62_fire_ticks_and_visual_flame_restoration,
    test_71_combat_legacy_reset,
    test_73_mace_wind_burst_reset,
    test_78_archaeology_brush_reset,
    test_117_post_rollback_teleport_movement_sync,
)
from tools.e2e.tests.bugs.test_bugs_world import (
    test_47_leash_boat_attachment_verification,
    test_48_music_sound_stopping_verification,
    test_50_item_frame_rotation_preservation,
    test_53_primed_tnt_rollback_preservation,
    test_54_disk_checkpoint_projectiles_and_tnt_loss,
    test_55_boat_passenger_dismount_on_movement_rollback,
    test_59_jukebox_audio_playback_after_rollback,
    test_60_wither_bossbar_health_restoration,
    test_63_fishing_hook_velocity_preservation,
    test_64_nether_spawn_determinism,
    test_65_bow_arrow_spread_determinism,
    test_66_tnt_fuse_deflection_determinism,
    test_67_fishing_nibble_reset,
    test_68_raid_active_wave_reset,
    test_69_weather_client_sync,
    test_70_chorus_fruit_teleport_determinism,
    test_72_zombie_villager_cure_animation,
    test_74_sculk_vibration_reset,
    test_75_redstone_lamp_visual_state,
    test_76_lightning_flash_cleanup,
    test_77_creaking_heart_connection,
    test_79_trial_spawner_tick_cleared,
    test_80_boat_cart_velocity_disk_loss,
    test_81_wither_client_bossbar_sync,
    test_82_wandering_trader_spawner_reset,
)
from tools.e2e.tests.scrub.test_scrubbing import (
    test_83_interactive_time_scrubbing_and_rewind,
    test_84_scrub_mob_motion_freeze_and_no_extrapolation,
    test_85_scrub_fov_bobbing_and_hurt_overlay,
    test_86_scrub_player_inventory_health_and_effects_no_dupe,
    test_87_scrub_mob_resurrection_and_tnt_explosion_revert,
)
from tools.e2e.tests.scrub.test_scrub_gameplay import (
    test_88_scrub_continuous_mob_motion_no_stutter,
    test_89_scrub_armor_and_equipment_rollback,
    test_90_scrub_experience_level_and_progress_rollback,
    test_91_scrub_dropped_item_pickup_and_reemergence,
    test_92_scrub_fire_ticks_and_extinguish_rollback,
    test_93_scrub_rapid_toggle_and_cancel_stability,
    test_94_scrub_container_furnace_cook_time_rollback,
    test_95_scrub_redstone_lamp_power_toggle_rollback,
    test_96_scrub_mass_block_fill_and_restore,
    test_97_scrub_weather_rain_and_thunder_rollback,
    test_98_scrub_flying_arrow_trajectory_rollback,
    test_99_scrub_cursor_bounds_clamping,
    test_100_scrub_rewind_subcommand_full_cycle,
    test_101_scrub_dispenser_prng_selection_determinism,
    test_102_scrub_chest_loot_table_seed_determinism,
    test_103_scrub_tnt_fuse_and_deterministic_deflection,
    test_104_scrub_villager_ai_schedule_determinism,
)
from tools.e2e.tests.scrub.test_scrub_continuity_world import (
    test_107_scrub_seamless_continuity_mobs_particles_and_cracks,
    test_108_scrub_villager_profession_and_mass_tnt_continuity,
    test_109_scrub_commit_no_sprint_effect,
    test_110_scrub_commit_no_sound_channel_leak,
    test_128_scrub_live_tnt_preview_multi_chunk_block_restoration,
    test_129_scrub_mob_species_villager_tp_and_dead_resurrection,
)
from tools.e2e.tests.scrub.test_scrub_seamless_motion import (
    test_140_scrub_seamless_hand_swing_and_block_breaking_continuity,
    test_141_scrub_seamless_mob_animation_and_resurrection_continuity,
    test_142_scrub_seamless_particle_position_velocity_and_age_continuity,
    test_143_scrub_preview_hand_and_mining_freeze_no_jitter,
    test_144_scrub_playback_speed_and_spline_interpolation,
)
from tools.e2e.tests.scrub.test_scrub_render_audio import (
    test_145_scrub_render_clocks_and_section_light,
    test_146_scrub_visual_fx_eye_height_effects_and_titles,
    test_147_scrub_streaming_audio_tape,
    test_148_scrub_seamless_commit_prematerialize_and_speed_fov,
    test_149_scrub_preview_cache_pool_gc_and_item_merge,
    test_151_scrub_freezes_player_water_current_and_gravity,
)
from tools.e2e.tests.scrub.test_scrub_disk_buffer import (
    test_123_scrub_mass_tnt_disk_persistence_on_reopen,
    test_152_scrub_ram_to_disk_spill_and_hud_tint,
    test_153_scrub_disk_cross_restart_persistence_and_commit,
    test_154_scrub_disk_circular_budget_eviction,
    test_158_scrub_instant_open_lazy_pools_and_rebase,
    test_159_scrub_compact_tail_and_realtime_spillover,
)

HEAVY_WORLD_GROUPS = {"chunks", "dimensions", "portals"}

# Empirical runtime weights (seconds) for LPT worker balancing; unreferenced tests default to 5s.
_TEST_WEIGHT_SEC = {
    136: 90,
    154: 50,
    130: 43,
    135: 41,
    138: 36,
    159: 35,
    152: 33,
    124: 32,
    134: 31,
    137: 31,
    158: 30,
    153: 30,
    123: 27,
    118: 25,
    127: 21,
    157: 21,
    139: 18,
    110: 16,
    122: 16,
    156: 13,
    128: 12,
    143: 9,
    150: 9,
    140: 8,
}


def _resolve_worker_count(raw_workers, num_tests, use_default_socket, fresh_worlds):
    if use_default_socket or not fresh_worlds or num_tests <= 1:
        return 1
    tok = str(raw_workers).strip().lower()
    if tok == "auto":
        if num_tests < 12:
            return 1
        cpus = os.cpu_count() or 2
        return max(1, min(4, cpus // 3, num_tests))
    try:
        n = int(tok)
    except ValueError:
        raise ValueError(f"Invalid --workers value {raw_workers!r}: expected integer >= 1 or 'auto'")
    if n < 1:
        raise ValueError(f"Invalid --workers value {raw_workers!r}: expected >= 1")
    return min(n, num_tests)


def _build_worker_batches(selected, workers):
    """LPT-balanced worker partitioning keeping world_settings on one worker for config isolation."""
    if workers <= 1:
        return [list(selected)]
    units = []
    ws_group = [t for t in selected if t[2] == "world_settings"]
    if ws_group:
        units.append((sum(_TEST_WEIGHT_SEC.get(t[0], 5) for t in ws_group), ws_group))
    for grp in sorted(HEAVY_WORLD_GROUPS):
        grp_items = [t for t in selected if t[2] == grp]
        if grp_items:
            units.append((sum(_TEST_WEIGHT_SEC.get(t[0], 5) for t in grp_items), grp_items))
    for t in selected:
        if t[2] == "world_settings" or t[2] in HEAVY_WORLD_GROUPS:
            continue
        units.append((_TEST_WEIGHT_SEC.get(t[0], 5), [t]))

    units.sort(key=lambda u: (-u[0], u[1][0][0]))
    loads = [0] * workers
    batches = [[] for _ in range(workers)]
    for weight, items in units:
        idx = min(range(workers), key=lambda i: (loads[i], len(batches[i]), i))
        batches[idx].extend(items)
        loads[idx] += weight

    for b in batches:
        b.sort(key=lambda t: t[0])
    return [b for b in batches if b]


class TestRunner:
    def __init__(self, harness, worker_label=""):
        self.h = harness
        self.worker_label = f"[{worker_label}] " if worker_label else ""
        self.passed = 0
        self.failed = 0
        self.results = []

    def log(self, test_id, name, status, duration, details=""):
        res = {
            "id": test_id,
            "name": name,
            "status": status,
            "duration_ms": int(duration * 1000),
            "details": details,
        }
        self.results.append(res)
        color = "\033[92m[PASS]\033[0m" if status == "PASS" else "\033[91m[FAIL]\033[0m"
        print(f" {self.worker_label}{color} {name} ({res['duration_ms']} ms) {details}", flush=True)
        if status == "PASS":
            self.passed += 1
        else:
            self.failed += 1

    def run_test(self, test_id, name, func):
        self.h.current_test_id = test_id
        print(f"\n--- {self.worker_label}Running: {name} ---", flush=True)
        start = time.time()
        try:
            func(self.h)
            self.log(test_id, name, "PASS", time.time() - start)
        except Exception as e:
            self.log(test_id, name, "FAIL", time.time() - start, str(e))


def build_test_catalog():
    return [
        (1, "Test 1: Unloaded Chunks Isolation", "chunks", test_1_unloaded_chunks),
        (2, "Test 2: Massive TNT Explosion Rollback", "explosions", test_2_tnt_explosion_rollback),
        (3, "Test 3: TNT Future Ignition Chain Isolation", "explosions", test_3_tnt_future_chain_isolation),
        (4, "Test 4: Fishing Bobber Preservation", "vehicles", test_4_fishing_bobber_preservation),
        (5, "Test 5: Boat Mount Rollback", "vehicles", test_5_boat_mount_rollback),
        (6, "Test 6: Remote Chunks Mob Cleanup", "mobs", test_6_remote_chunks_mob_cleanup),
        (7, "Test 7: Villager AI Determinism", "mobs", test_7_villager_ai_determinism),
        (8, "Test 8: Spawner Determinism", "mobs", test_8_spawner_determinism),
        (9, "Test 9: Return by Death Fatal Fall", "death", test_9_return_by_death_fatal_fall),
        (10, "Test 10: Multiple Fall Cycles Anti-Invulnerability", "death", test_10_multiple_fall_cycles),
        (11, "Test 11: Timeline Branching with Named Slots", "slots", test_11_slots_branching),
        (12, "Test 12: Selective Rollback Policy", "policies", test_12_policy_selective_inventory),
        (13, "Test 13: Machine-Readable AI Telemetry JSON", "ai", test_13_ai_json_telemetry),
        (14, "Test 14: Chest Container Inventory Rollback", "containers", test_14_chest_container_rollback),
        (15, "Test 15: Piston and Redstone State Rollback", "containers", test_15_piston_redstone_machine),
        (16, "Test 16: Flying Projectile Arrow Determinism", "vehicles", test_16_flying_arrow_projectile),
        (17, "Test 17: End Dragon Bossbar Cross-Dimension Rollback", "dimensions", test_17_end_dragon_bossbar_rollback),
        (18, "Test 18: Drowning and Damage After Rewind", "death", test_18_drowning_and_damage_after_rewind),
        (19, "Test 19: Tick Rate and Freeze Rollback", "world", test_19_tick_rate_and_freeze_rollback),
        (20, "Test 20: World Spawn and Difficulty Lock", "world", test_20_world_spawn_and_difficulty_lock),
        (21, "Test 21: Scheduled Function Cancellation", "world", test_21_schedule_function_cancellation),
        (22, "Test 22: Biome Palette FillBiome Rollback", "world", test_22_fillbiome_rollback),
        (23, "Test 23: Weather and Thunder State Rollback", "world", test_23_weather_and_thunder_rollback),
        (24, "Test 24: Nether Portal Cold Chunk Disappearance Fix", "portals", test_24_nether_portal_cold_chunk),
        (25, "Test 25: Flying Ender Pearl Discard", "portals", test_25_flying_ender_pearl_discard),
        (26, "Test 26: Portal Processor Cooldown Reset", "portals", test_26_portal_processor_cooldown),
        (27, "Test 27: End Credits Respawn Safety", "portals", test_27_end_credits_respawn_safety),
        (28, "Test 28: Shoulder Parrots Rollback", "mobs", test_28_shoulder_parrots_rollback),
        (29, "Test 29: Neutral Mob Anger Reset", "mobs", test_29_neutral_mob_anger_reset),
        (30, "Test 30: Leash Distance Preservation", "mobs", test_30_leash_distance_preservation),
        (31, "Test 31: Slime Jump Delay Determinism", "mobs", test_31_slime_jump_delay_determinism),
        (32, "Test 32: Sleeping Villager Day Schedule Sync", "mobs", test_32_sleeping_villager_day_schedule),
        (33, "Test 33: Furnace Cook and Burn Time Rollback", "containers", test_33_furnace_cook_and_burn_time),
        (34, "Test 34: Hopper Transfer Cooldown Preservation", "containers", test_34_hopper_transfer_cooldown),
        (35, "Test 35: Item Frame and ArmorStand Duplication Safety", "containers", test_35_item_frame_duplication_safety),
        (36, "Test 36: Player Cursor Inventory Retention", "containers", test_36_creative_cursor_item_retention),
        (37, "Test 37: Raid Bad Omen Determinism", "determinism", test_37_raid_determinism_and_coords),
        (38, "Test 38: Chest Loot Table Preservation", "determinism", test_38_chest_loot_table_determinism),
        (39, "Test 39: Explored Map Fog of War Rollback", "determinism", test_39_explored_map_fog_of_war),
        (40, "Test 40: Subchunk Palette Bounds Y 318 and -50", "determinism", test_40_subchunk_palette_expansion_bounds),
        (41, "Test 41: Disk Checkpoint Reopen and Anti-XRay Rollback", "slots", test_41_disk_checkpoint_reopen_and_rollback),
        (42, "Test 42: Sheep Sheared and Wool Color Rollback", "mobs", test_42_sheep_sheared_and_color_rollback),
        (43, "Test 43: Potion Effects Cleared on Rollback", "death", test_43_potion_effects_cleared_on_rollback),
        (44, "Test 44: Disk Checkpoint Singleplayer UUID Fallback", "slots", test_44_disk_checkpoint_singleplayer_uuid_fallback),
        (45, "Test 45: Fishing Bobber Unheld Rod Rollback", "vehicles", test_45_fishing_bobber_unheld_rod_rollback),
        (46, "Test 46: Nether Portal Creative Rollback and Reenter", "portals", test_46_nether_portal_creative_rollback_and_reenter),
        (47, "Test 47: Leash Boat Attachment Verification", "investigation", test_47_leash_boat_attachment_verification),
        (48, "Test 48: Music and Ambient StopSound Verification", "investigation", test_48_music_sound_stopping_verification),
        (49, "Test 49: Thrown Splash Potion Cloud Preservation", "investigation", test_49_thrown_potion_cloud_preservation),
        (50, "Test 50: Item Frame Rotation Preservation", "investigation", test_50_item_frame_rotation_preservation),
        (51, "Test 51: Powder Snow TicksFrozen Preservation", "investigation", test_51_powder_snow_ticks_frozen_preservation),
        (52, "Test 52: Container and GUI Forced Closure", "investigation", test_52_gui_closure_verification),
        (53, "Test 53: Primed TNT Rollback Preservation", "investigation", test_53_primed_tnt_rollback_preservation),
        (54, "Test 54: Disk Checkpoint Projectiles and TNT Loss", "investigation", test_54_disk_checkpoint_projectiles_and_tnt_loss),
        (55, "Test 55: Boat Passenger Dismount on Movement Rollback", "investigation", test_55_boat_passenger_dismount_on_movement_rollback),
        (56, "Test 56: Singleplayer Shield Cooldown Restoration", "investigation", test_56_singleplayer_shield_cooldown_restoration),
        (57, "Test 57: Fall Flying Elytra Mode Restoration", "investigation", test_57_fall_flying_elytra_mode_restoration),
        (58, "Test 58: Using Item Interruption on Rollback", "investigation", test_58_using_item_interruption_on_rollback),
        (59, "Test 59: Jukebox Audio Playback After Rollback", "investigation", test_59_jukebox_audio_playback_after_rollback),
        (60, "Test 60: Wither BossBar Health Restoration", "investigation", test_60_wither_bossbar_health_restoration),
        (61, "Test 61: Poison Effect Recovery After Expiry", "investigation", test_61_poison_effect_recovery_after_expiry),
        (62, "Test 62: Fire Ticks and Visual Flame Restoration", "investigation", test_62_fire_ticks_and_visual_flame_restoration),
        (63, "Test 63: Fishing Hook Velocity Preservation", "investigation", test_63_fishing_hook_velocity_preservation),
        (64, "Test 64: Nether Spawn Determinism", "investigation", test_64_nether_spawn_determinism),
        (65, "Test 65: Bow Arrow Spread Determinism", "investigation", test_65_bow_arrow_spread_determinism),
        (66, "Test 66: TNT Fuse Deflection Determinism", "investigation", test_66_tnt_fuse_deflection_determinism),
        (67, "Test 67: Fishing Nibble Reset", "investigation", test_67_fishing_nibble_reset),
        (68, "Test 68: Raid Active Wave Reset", "investigation", test_68_raid_active_wave_reset),
        (69, "Test 69: Weather Client Sync", "investigation", test_69_weather_client_sync),
        (70, "Test 70: Chorus Fruit Teleport Determinism", "investigation", test_70_chorus_fruit_teleport_determinism),
        (71, "Test 71: Combat Legacy Reset", "investigation", test_71_combat_legacy_reset),
        (72, "Test 72: Zombie Villager Cure Animation", "investigation", test_72_zombie_villager_cure_animation),
        (73, "Test 73: Mace Wind Burst Reset", "investigation", test_73_mace_wind_burst_reset),
        (74, "Test 74: Sculk Vibration Reset", "investigation", test_74_sculk_vibration_reset),
        (75, "Test 75: Redstone Lamp Visual State", "investigation", test_75_redstone_lamp_visual_state),
        (76, "Test 76: Lightning Flash Cleanup", "investigation", test_76_lightning_flash_cleanup),
        (77, "Test 77: Creaking Heart Connection", "investigation", test_77_creaking_heart_connection),
        (78, "Test 78: Archaeology Brush Reset", "investigation", test_78_archaeology_brush_reset),
        (79, "Test 79: Trial Spawner Tick Cleared", "investigation", test_79_trial_spawner_tick_cleared),
        (80, "Test 80: Boat and Cart Velocity Disk Loss", "investigation", test_80_boat_cart_velocity_disk_loss),
        (81, "Test 81: Wither Client BossBar Sync", "investigation", test_81_wither_client_bossbar_sync),
        (82, "Test 82: Wandering Trader Spawner Reset", "investigation", test_82_wandering_trader_spawner_reset),
        (83, "Test 83: Interactive Time Scrubbing and Rewind", "scrubbing", test_83_interactive_time_scrubbing_and_rewind),
        (84, "Test 84: Scrub Mob Motion Freeze and No Extrapolation", "scrubbing", test_84_scrub_mob_motion_freeze_and_no_extrapolation),
        (85, "Test 85: Scrub FOV Bobbing and Hurt Overlay", "scrubbing", test_85_scrub_fov_bobbing_and_hurt_overlay),
        (86, "Test 86: Scrub Player Inventory, Health, and Effects No Dupe", "scrubbing", test_86_scrub_player_inventory_health_and_effects_no_dupe),
        (87, "Test 87: Scrub Mob Resurrection and TNT Revert", "scrubbing", test_87_scrub_mob_resurrection_and_tnt_explosion_revert),
        (88, "Test 88: Scrub Continuous Mob Motion No Stutter", "scrubbing", test_88_scrub_continuous_mob_motion_no_stutter),
        (89, "Test 89: Scrub Armor and Equipment Rollback", "scrubbing", test_89_scrub_armor_and_equipment_rollback),
        (90, "Test 90: Scrub Experience Level and Progress Rollback", "scrubbing", test_90_scrub_experience_level_and_progress_rollback),
        (91, "Test 91: Scrub Dropped Item Pickup and Reemergence", "scrubbing", test_91_scrub_dropped_item_pickup_and_reemergence),
        (92, "Test 92: Scrub Fire Ticks and Extinguish Rollback", "scrubbing", test_92_scrub_fire_ticks_and_extinguish_rollback),
        (93, "Test 93: Scrub Rapid Toggle and Cancel Stability", "scrubbing", test_93_scrub_rapid_toggle_and_cancel_stability),
        (94, "Test 94: Scrub Container Furnace Cook Time Rollback", "scrubbing", test_94_scrub_container_furnace_cook_time_rollback),
        (95, "Test 95: Scrub Redstone Lamp Power Toggle Rollback", "scrubbing", test_95_scrub_redstone_lamp_power_toggle_rollback),
        (96, "Test 96: Scrub Mass Block Fill and Restore", "scrubbing", test_96_scrub_mass_block_fill_and_restore),
        (97, "Test 97: Scrub Weather Rain and Thunder Rollback", "scrubbing", test_97_scrub_weather_rain_and_thunder_rollback),
        (98, "Test 98: Scrub Flying Arrow Trajectory Rollback", "scrubbing", test_98_scrub_flying_arrow_trajectory_rollback),
        (99, "Test 99: Scrub Cursor Bounds Clamping", "scrubbing", test_99_scrub_cursor_bounds_clamping),
        (100, "Test 100: Scrub Rewind Subcommand Full Cycle", "scrubbing", test_100_scrub_rewind_subcommand_full_cycle),
        (101, "Test 101: Scrub Dispenser PRNG Selection Determinism", "determinism", test_101_scrub_dispenser_prng_selection_determinism),
        (102, "Test 102: Scrub Chest Loot Table Seed Determinism", "determinism", test_102_scrub_chest_loot_table_seed_determinism),
        (103, "Test 103: Scrub TNT Fuse and Deterministic Deflection", "determinism", test_103_scrub_tnt_fuse_and_deterministic_deflection),
        (104, "Test 104: Scrub Villager AI Schedule Determinism", "determinism", test_104_scrub_villager_ai_schedule_determinism),
        (105, "Test 105: Dev Mode Chat Filtering", "world_settings", test_105_dev_mode_chat_filtering),
        (106, "Test 106: Logs Directory Structure", "world_settings", test_106_logs_directory_structure),
        (107, "Test 107: Scrub Seamless Continuity Mobs Particles Cracks", "scrubbing", test_107_scrub_seamless_continuity_mobs_particles_and_cracks),
        (108, "Test 108: Scrub Villager Profession and Mass TNT Continuity", "scrubbing", test_108_scrub_villager_profession_and_mass_tnt_continuity),
        (109, "Test 109: Scrub Commit No Sprint Effect", "scrubbing", test_109_scrub_commit_no_sprint_effect),
        (110, "Test 110: Scrub Commit No Sound Channel Leak", "scrubbing", test_110_scrub_commit_no_sound_channel_leak),
        (111, "Test 111: Settings UI Toggles, Search and Persistence", "world_settings", test_111_settings_ui_toggles_search_and_persistence),
        (112, "Test 112: Scrub Blocks Chat Keys and Dark HUD Controls", "scrubbing", test_112_scrub_blocks_chat_and_hud_controls),
        (113, "Test 113: Checkpoint Inside Creative, Chat and Containers", "ui_state", test_113_checkpoint_inside_creative_chat_and_containers),
        (114, "Test 114: Text Focus Ctrl+U and Reversible UI Scrub", "scrubbing", test_114_text_focus_ctrl_u_and_reversible_ui_scrub),
        (115, "Test 115: RReturn Menu Icons and Per-Player Overrides", "world_settings", test_115_rreturn_menu_icons_and_per_player_overrides),
        (116, "Test 116: Death Rollback Toggle On Off", "death", test_116_death_rollback_toggle),
        (117, "Test 117: Post-Rollback Teleport Movement Sync", "investigation", test_117_post_rollback_teleport_movement_sync),
        (118, "Test 118: Mods Global vs World K Settings Menu Isolation", "world_settings", test_118_mods_global_vs_world_settings),
        (119, "Test 119: Crafting Table Scrub and Post-Rollback Interaction", "scrubbing", test_119_crafting_table_scrub_and_post_rollback_interaction),
        (120, "Test 120: Scrub Furnace Cooking Progress Client Sync", "scrubbing", test_120_scrub_furnace_cooking_progress_client_sync),
        (121, "Test 121: Scrub Creative Survival HUD Mode and XP Transitions", "scrubbing", test_121_scrub_creative_survival_hud_mode_and_xp_transitions),
        (122, "Test 122: Scrub F3+F4 GameModeSwitcher Display", "scrubbing", test_122_scrub_f3_f4_gamemode_switcher_display),
        (123, "Test 123: Scrub Mass TNT Disk Persistence on Reopen", "scrubbing", test_123_scrub_mass_tnt_disk_persistence_on_reopen),
        (124, "Test 124: Disk Checkpoint Reopen Entity Type Client Sync", "slots", test_124_disk_checkpoint_reopen_entity_type_client_sync),
        (125, "Test 125: Chat History Rollback and Scrub", "ui_state", test_125_chat_history_rollback_and_scrub),
        (126, "Test 126: Sign Editor Wheel and Scrub HUD Drag Lock", "scrubbing", test_126_sign_edit_wheel_and_scrub_hud_drag_lock),
        (127, "Test 127: UI Polish Boss Default Players Heads and Modes", "world_settings", test_127_ui_polish_boss_default_players_heads_and_modes),
        (128, "Test 128: Scrub Live TNT Multi-Chunk Preview Restoration", "scrubbing", test_128_scrub_live_tnt_preview_multi_chunk_block_restoration),
        (129, "Test 129: Scrub Mob Species Villager TP and Dead Resurrection", "scrubbing", test_129_scrub_mob_species_villager_tp_and_dead_resurrection),
        (130, "Test 130: Mass 11x11 TNT Fill Chain Determinism", "explosions", test_130_mass_tnt_fill_11x11_chain_determinism),
        (131, "Test 131: F5 Perspective Save Rollback and Scrub", "ui_state", test_131_f5_perspective_save_rollback_and_scrub),
        (132, "Test 132: Creative Hotbar Direct Place Clears Hand on Scrub", "scrubbing", test_132_creative_hotbar_direct_place_clears_hand_on_scrub),
        (133, "Test 133: Virtual Cursor Scrub and Commit Warp", "scrubbing", test_133_virtual_cursor_scrub_and_commit_warp),
        (134, "Test 134: Mob Creation RNG and UUID Determinism", "determinism", test_134_mob_creation_rng_and_uuid_determinism),
        (135, "Test 135: Trial Spawner, Creaking Heart, and Raid Determinism", "determinism", test_135_trial_spawner_creaking_and_raid_determinism),
        (136, "Test 136: Custom Spawner Schedules Rollback Determinism", "determinism", test_136_custom_spawner_schedules_rollback_determinism),
        (137, "Test 137: Scrub Commit Camera Turn and World Load Gate", "scrubbing", test_137_scrub_commit_camera_turn_and_world_load_gate),
        (138, "Test 138: Scrub Commit Chunk Streaming and No LOD Holes", "scrubbing", test_138_scrub_commit_chunk_streaming_and_no_lod_holes),
        (139, "Test 139: Scrub Nether Portal to Overworld Lighting and Seamless", "scrubbing", test_139_scrub_nether_portal_to_overworld_lighting_and_seamless),
        (150, "Test 150: Villager Trading UI Scrub and Rollback", "ui_state", test_150_villager_trading_ui_scrub_and_rollback),
        (140, "Test 140: Scrub Seamless Hand Swing and Block Breaking Continuity", "scrubbing", test_140_scrub_seamless_hand_swing_and_block_breaking_continuity),
        (141, "Test 141: Scrub Seamless Mob Animation and Resurrection Continuity", "scrubbing", test_141_scrub_seamless_mob_animation_and_resurrection_continuity),
        (142, "Test 142: Scrub Seamless Particle Position Velocity and Age Continuity", "scrubbing", test_142_scrub_seamless_particle_position_velocity_and_age_continuity),
        (143, "Test 143: Scrub Preview Hand and Mining Freeze No Jitter", "scrubbing", test_143_scrub_preview_hand_and_mining_freeze_no_jitter),
        (144, "Test 144: Scrub Playback Speed and Spline Interpolation", "scrubbing", test_144_scrub_playback_speed_and_spline_interpolation),
        (145, "Test 145: Scrub Render Clocks and Section Light", "scrubbing", test_145_scrub_render_clocks_and_section_light),
        (146, "Test 146: Scrub Visual FX Eye Height Effects and Titles", "scrubbing", test_146_scrub_visual_fx_eye_height_effects_and_titles),
        (147, "Test 147: Scrub Streaming Tape Audio Engine", "scrubbing", test_147_scrub_streaming_audio_tape),
        (148, "Test 148: Scrub Seamless Commit Pre-Materialization and Speed FOV", "scrubbing", test_148_scrub_seamless_commit_prematerialize_and_speed_fov),
        (149, "Test 149: Scrub Preview Cache Pool GC and Item Merge", "scrubbing", test_149_scrub_preview_cache_pool_gc_and_item_merge),
        (151, "Test 151: Scrub Freezes Player Water Current and Gravity", "scrubbing", test_151_scrub_freezes_player_water_current_and_gravity),
        (152, "Test 152: Scrub RAM-to-Disk Spillover and HUD Tint", "scrubbing", test_152_scrub_ram_to_disk_spill_and_hud_tint),
        (153, "Test 153: Scrub Disk Cross-Restart Persistence and Commit", "scrubbing", test_153_scrub_disk_cross_restart_persistence_and_commit),
        (154, "Test 154: Scrub Disk Circular Budget Eviction", "scrubbing", test_154_scrub_disk_circular_budget_eviction),
        (155, "Test 155: Fast CoW Hot Rollback and RRCH Cold Load", "slots", test_155_fast_cow_hot_rollback_and_rrch_cold_load),
        (156, "Test 156: True TNT Impulse and Chain Fuse Determinism", "explosions", test_156_tnt_impulse_determinism),
        (157, "Test 157: Slots Tab UI Management and Screenshots", "slots", test_157_slots_ui_management_and_screenshots),
        (158, "Test 158: Scrub Instant Open Lazy Pools and Rebase", "scrubbing", test_158_scrub_instant_open_lazy_pools_and_rebase),
        (159, "Test 159: Scrub Compact Tail and Realtime Spillover", "scrubbing", test_159_scrub_compact_tail_and_realtime_spillover),
        (160, "Test 160: Mod API Status, Plan, Slots, Blocks and BlockEntities", "mod_api", test_160_api_status_plan_slots_and_selective_blocks_and_be),
        (161, "Test 161: Mod API Selective Entities and Rollback Overrides", "mod_api", test_161_api_selective_entities_and_overrides),
        (162, "Test 162: Mod API Selective Player Merge and World Globals", "mod_api", test_162_api_selective_player_and_globals),
        (163, "Test 163: Mod API Scrub CLI and Scrub-Only Rules", "mod_api", test_163_api_scrub_cli_and_scrub_only_rules),
        (164, "Test 164: Operation Status HUD Badge and Settings Toggle", "world_settings", test_164_operation_status_hud_badge_and_toggle),
        (165, "Test 165: Chunk Unload Disk Rollback Fast and Byte-Exact", "slots", test_165_chunk_unload_disk_rollback_fast_and_exact),
        (166, "Test 166: Mob Determinism Light, Path Cache, and Chunk Walk", "determinism", test_166_mob_determinism_light_path_and_chunk_walk),
    ]


def _ensure_worker_world_healthy(h, active_world, label, force_reopen=False, keep_worlds=False):
    try:
        st = h.state()
    except Exception:
        st = None
    scr = st.get("screen") if isinstance(st, dict) else None
    healthy_playing = scr == "playing" and bool(st.get("player"))
    if healthy_playing and h.world == active_world and not force_reopen:
        return
    if st is not None:
        try:
            h.open_world(active_world, seed=12345)
            return
        except Exception as exc:
            print(f" [{label}] open_world recovery failed ({exc}); restarting client...", flush=True)
    else:
        print(f" [{label}] Client connection unhealthy; restarting isolated client...", flush=True)
    h.restart_instance(world_name=active_world, keep_worlds=keep_worlds)


def run_worker_batch(worker_idx, batch, use_default_socket=False, fresh_worlds=True, keep_worlds=False):
    stamp = int(time.time())
    base_world = f"rreturn_e2e_w{worker_idx}_{stamp}"
    if use_default_socket:
        h = RReturnHarness(world=base_world, attach_live=True)
        label = ""
    else:
        sock = Path(tempfile.gettempdir()) / f"rreturn_w{worker_idx}_{os.getpid()}_{stamp}.sock"
        h = RReturnHarness(socket_path=sock, world=base_world)
        label = f"W{worker_idx}"

    h.connect(timeout=60)
    if fresh_worlds and not h.launched_new_process:
        h.open_world(f"{base_world}_core", seed=12345)
    else:
        h.wait_ready(timeout=60)
    runner = TestRunner(h, worker_label=label)
    active_world = h.world

    try:
        light_tests = [t for t in batch if t[2] not in HEAVY_WORLD_GROUPS]
        heavy_tests = [t for t in batch if t[2] in HEAVY_WORLD_GROUPS]

        if light_tests:
            prev_failed = False
            for test_id, name, _, fn in light_tests:
                if fresh_worlds and not use_default_socket:
                    _ensure_worker_world_healthy(
                        h, active_world, label, force_reopen=prev_failed, keep_worlds=keep_worlds
                    )
                prev_fails_before = runner.failed
                runner.run_test(test_id, name, fn)
                prev_failed = runner.failed > prev_fails_before

        if heavy_tests:
            last_group = None
            prev_failed = False
            for idx, (test_id, name, grp, fn) in enumerate(heavy_tests):
                if fresh_worlds and (grp != last_group or (idx == 0 and light_tests)):
                    active_world = f"{base_world}_{grp}"
                    if not use_default_socket:
                        _ensure_worker_world_healthy(
                            h, active_world, label, force_reopen=True, keep_worlds=keep_worlds
                        )
                    else:
                        h.open_world(active_world, seed=12345)
                    last_group = grp
                elif fresh_worlds and not use_default_socket:
                    _ensure_worker_world_healthy(
                        h, active_world, label, force_reopen=prev_failed, keep_worlds=keep_worlds
                    )
                prev_fails_before = runner.failed
                runner.run_test(test_id, name, fn)
                prev_failed = runner.failed > prev_fails_before
    finally:
        if use_default_socket:
            if fresh_worlds:
                h.cleanup_worlds(keep_worlds=keep_worlds)
            if h.launched_new_process:
                h.stop_instance(keep_worlds=keep_worlds)
            else:
                h.close()
                if fresh_worlds and not keep_worlds:
                    purge_test_worlds_on_disk(h.instance)
        else:
            h.stop_instance(keep_worlds=keep_worlds)
            if h.socket_path.exists():
                h.socket_path.unlink(missing_ok=True)
    return runner


def main():
    parser = argparse.ArgumentParser(description="RReturn E2E modular test suite for Horizon engine")
    parser.add_argument(
        "--test",
        nargs="+",
        default=["all"],
        help="Test number(s) or search string(s), space or comma separated",
    )
    parser.add_argument(
        "--group",
        type=str,
        default=None,
        help="Filter by group name from build_test_catalog()",
    )
    parser.add_argument(
        "--fast",
        "--smoke",
        action="store_true",
        help="Run 5 fast representative smoke tests instead of the full suite",
    )
    parser.add_argument(
        "--shard",
        type=str,
        default=None,
        help="Run balanced shard I/N (e.g. 1/4) for CI matrix parallelization",
    )
    parser.add_argument(
        "--workers",
        type=str,
        default="auto",
        help="Number of parallel isolated game instances ('auto' or integer >= 1; default: auto)",
    )
    parser.add_argument(
        "--in-place",
        action="store_true",
        help="Run inside the currently open world without creating fresh temporary worlds",
    )
    parser.add_argument(
        "--keep-worlds",
        action="store_true",
        help="Keep temporary rreturn_e2e_* worlds in saves/ after the run",
    )
    parser.add_argument(
        "--isolated",
        action="store_true",
        default=True,
        help="Use a dedicated temporary control socket (default)",
    )
    parser.add_argument(
        "--attach-live",
        action="store_true",
        help="Attach to the default live control socket instead of an isolated socket",
    )
    args = parser.parse_args()

    catalog = build_test_catalog()
    selected = catalog
    if args.fast:
        fast_ids = {1, 2, 9, 14, 19}
        selected = [t for t in selected if t[0] in fast_ids]
    elif args.group:
        selected = [t for t in selected if t[2].lower() == args.group.lower()]

    raw_tokens = []
    for item in args.test:
        for part in str(item).split(","):
            tok = part.strip()
            if tok:
                raw_tokens.append(tok)
    if raw_tokens and not (len(raw_tokens) == 1 and raw_tokens[0].lower() == "all"):
        wanted_ids = set()
        wanted_substrs = []
        for tok in raw_tokens:
            try:
                wanted_ids.add(int(tok))
            except ValueError:
                wanted_substrs.append(tok.lower())
        selected = [
            t
            for t in selected
            if t[0] in wanted_ids or any(sub in t[1].lower() for sub in wanted_substrs)
        ]

    if not selected:
        groups = sorted({t[2] for t in catalog})
        print(
            f"[FAIL] No tests matched filters (group={args.group!r}, test={args.test!r}). "
            f"Available groups: {', '.join(groups)}",
            file=sys.stderr,
        )
        sys.exit(2)

    if args.shard:
        try:
            idx_s, total_s = args.shard.split("/", 1)
            shard_idx, shard_total = int(idx_s), int(total_s)
            if not (1 <= shard_idx <= shard_total):
                raise ValueError
        except ValueError:
            print(f"[FAIL] Invalid --shard {args.shard!r}; expected I/N with 1 <= I <= N", file=sys.stderr)
            sys.exit(2)
        # Distribute heavy groups round-robin across shards while keeping per-test order deterministic.
        ordered = sorted(
            selected,
            key=lambda t: (0 if t[2] == "determinism" else (1 if t[2] in HEAVY_WORLD_GROUPS or t[0] == 130 else 2), t[0]),
        )
        selected = sorted(
            (t for i, t in enumerate(ordered) if (i % shard_total) == (shard_idx - 1)),
            key=lambda t: t[0],
        )

    fresh_worlds = not args.in_place
    use_default_socket = bool(args.attach_live)
    try:
        workers = _resolve_worker_count(args.workers, len(selected), use_default_socket, fresh_worlds)
    except ValueError as exc:
        print(f"[FAIL] {exc}", file=sys.stderr)
        sys.exit(2)
    print(
        f"\n[RReturn E2E] Running {len(selected)} tests (workers={workers}, "
        f"isolated={not use_default_socket}, fresh_worlds={fresh_worlds})"
    )

    total_start = time.time()
    if workers == 1:
        runners = [
            run_worker_batch(
                1,
                selected,
                use_default_socket=use_default_socket,
                fresh_worlds=fresh_worlds,
                keep_worlds=args.keep_worlds,
            )
        ]
    else:
        batches = _build_worker_batches(selected, workers)
        with ThreadPoolExecutor(max_workers=len(batches)) as pool:
            futures = [
                pool.submit(
                    run_worker_batch,
                    w_idx + 1,
                    batch,
                    False,
                    fresh_worlds,
                    args.keep_worlds,
                )
                for w_idx, batch in enumerate(batches)
            ]
            runners = [f.result() for f in futures]

    total_duration = time.time() - total_start
    passed = sum(r.passed for r in runners)
    failed = sum(r.failed for r in runners)

    print(
        f"\n[RReturn E2E] Total: {passed + failed} | Passed: \033[92m{passed}\033[0m | "
        f"Failed: \033[91m{failed}\033[0m | Time: {total_duration:.2f}s"
    )

    if failed > 0:
        sys.exit(1)


if __name__ == "__main__":
    main()