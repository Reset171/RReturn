"""Advanced scrubbing E2E tests covering mob motion, inventory, containers, weather, and CLI."""

import json
import os
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path
from tools.rreturn_harness import LAUNCHER_BIN, RReturnHarness, default_saves_dir, launch_game
from . import setup_clean_env as _base_clean_env


def _parse_res(res):
    if isinstance(res, dict):
        return res
    if isinstance(res, str):
        try:
            return json.loads(res)
        except Exception:
            start = res.find("{")
            if start != -1:
                return json.loads(res[start:])
    return {}


def _parse_pos(chat_str):
    nums = re.findall(r"[-+]?\d*\.?\d+(?:[eE][-+]?\d+)?", str(chat_str))
    if len(nums) >= 3:
        return [float(nums[0]), float(nums[1]), float(nums[2])]
    return None


def _setup_scrub(h):
    _base_clean_env(h)
    h.rreturn("scrub on")


def _server_tick(h):
    st = _parse_res(h.rreturn("status --json"))
    assert isinstance(st.get("game_time"), int), f"Invalid status JSON: {st}"
    return st["game_time"]


def _scrub_seek_to_tick(h, target_tick):
    info = h.rreturn("scrub seek_ticks 0")
    m = re.search(r"to tick\s+(-?\d+(?:\.\d+)?)\s+\(", str(info))
    assert m is not None, f"Unexpected scrub seek output: {info}"
    curr_tick = float(m.group(1))
    delta = round(float(target_tick) - curr_tick)
    res = h.rreturn(f"scrub seek_ticks {delta}")
    assert re.search(r"to tick\s+(-?\d+(?:\.\d+)?)\s+\(", str(res)) is not None, (
        f"Failed scrub seek to {target_tick} (delta={delta}): {res}"
    )


def test_88_scrub_continuous_mob_motion_no_stutter(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("kill @e[tag=test88_zombie]")
    h.wait(2)

    h.command("summon minecraft:zombie 0.5 65.0 2.0 {Tags:['test88_zombie'],NoAI:1b}")
    h.wait(15)
    assert h.has_entity("@e[tag=test88_zombie]"), "Test 88 zombie did not spawn"

    h.command("tp @e[tag=test88_zombie] 0.5 65.0 8.0")
    h.wait(10)

    raw_anchor = h.data_get_entity("@e[tag=test88_zombie,limit=1]", "Pos")
    pos_anchor = _parse_pos(raw_anchor)
    assert pos_anchor is not None, f"Could not parse Pos at anchor: {raw_anchor}"
    z_anchor = pos_anchor[2]
    assert z_anchor >= 7.5, f"Zombie did not move to target pos: {z_anchor}"

    res = h.rreturn("scrub start")
    assert "started" in str(res).lower(), f"Unexpected scrub start response: {res}"
    h.rreturn("scrub step -12.0")
    h.rreturn("scrub commit")
    h.wait(4)

    raw_rewound = h.data_get_entity("@e[tag=test88_zombie,limit=1]", "Pos")
    pos_rewound = _parse_pos(raw_rewound)
    assert pos_rewound is not None, f"Could not parse rewound Pos: {raw_rewound}"
    z_rewound = pos_rewound[2]

    assert z_rewound < z_anchor - 4.0, (
        f"Zombie position did not rewind back: anchor={z_anchor}, rewound={z_rewound}"
    )

    h.command("kill @e[tag=test88_zombie]")
    h.wait(2)


def test_89_scrub_armor_and_equipment_rollback(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("clear @s")
    h.wait(10)
    clear_tick = _server_tick(h)

    h.command("give @s minecraft:diamond_helmet")
    h.command("give @s minecraft:shield")
    h.wait(15)

    raw_armor = str(h.data_get_entity("@s", "Inventory"))
    assert "diamond_helmet" in raw_armor, f"Helmet not given: {raw_armor}"
    assert "shield" in raw_armor, f"Shield not given: {raw_armor}"

    h.rreturn("scrub start")
    _scrub_seek_to_tick(h, clear_tick)
    h.rreturn("scrub commit")
    h.wait(4)

    raw_armor_after = str(h.data_get_entity("@s", "Inventory"))
    assert "diamond_helmet" not in raw_armor_after, f"Helmet remained in inventory: {raw_armor_after}"
    assert "shield" not in raw_armor_after, f"Shield remained in inventory: {raw_armor_after}"


def test_90_scrub_experience_level_and_progress_rollback(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("xp set @s 0 levels")
    h.command("xp set @s 0 points")
    h.wait(10)

    h.command("xp add @s 25 levels")
    h.wait(12)
    raw_xp = str(h.data_get_entity("@s", "XpLevel"))
    assert "25" in raw_xp, f"Expected 25 XP levels: {raw_xp}"

    h.rreturn("scrub start")
    h.rreturn("scrub step -14.0")
    h.rreturn("scrub commit")
    h.wait(4)

    raw_xp_after = str(h.data_get_entity("@s", "XpLevel"))
    nums = re.findall(r"\d+", raw_xp_after.split(":")[-1])
    lvl = int(nums[0]) if nums else -1
    assert lvl == 0, f"XP level was not reverted to 0: {raw_xp_after}"


def test_91_scrub_dropped_item_pickup_and_reemergence(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("kill @e[tag=test91_item]")
    h.wait(2)

    h.command("summon minecraft:item 2.5 65.0 2.5 {Tags:['test91_item'],Item:{id:\"minecraft:netherite_ingot\",count:3}}")
    h.wait(15)
    assert h.has_entity("@e[tag=test91_item]"), "Dropped item did not spawn"

    h.command("kill @e[tag=test91_item]")
    h.wait(10)
    assert not h.has_entity("@e[tag=test91_item]"), "Item was not killed"

    h.rreturn("scrub start")
    h.rreturn("scrub step -14.0")
    h.rreturn("scrub commit")
    h.wait(4)

    assert h.has_entity("@e[tag=test91_item]"), "Dropped item did NOT re-emerge on scrub rewind!"
    h.command("kill @e[tag=test91_item]")
    h.wait(2)


def test_92_scrub_fire_ticks_and_extinguish_rollback(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("kill @e[tag=test92_cow]")
    h.command("weather clear")
    h.command("setblock 0 67 2 minecraft:stone")
    h.wait(2)

    h.command("summon minecraft:cow 0.5 65.0 2.0 {Tags:['test92_cow'],NoAI:1b}")
    h.wait(10)
    assert h.has_entity("@e[tag=test92_cow]"), "Test 92 cow did not spawn"

    h.command("data modify entity @e[tag=test92_cow,limit=1] Fire set value 200s")
    h.wait(10)
    raw_fire = str(h.data_get_entity("@e[tag=test92_cow,limit=1]", "Fire"))
    nums = re.findall(r"[-+]?\d+", raw_fire.split(":")[-1])
    fire_val = int(nums[0]) if nums else 0
    assert fire_val > 50, f"Expected fire ticks > 50: {raw_fire}"

    h.command("data modify entity @e[tag=test92_cow,limit=1] Fire set value 0s")
    h.wait(10)
    raw_fire_ext = str(h.data_get_entity("@e[tag=test92_cow,limit=1]", "Fire"))
    nums_ext = re.findall(r"[-+]?\d+", raw_fire_ext.split(":")[-1])
    fire_ext_val = int(nums_ext[0]) if nums_ext else 0
    assert fire_ext_val <= 0, f"Expected fire extinguished: {raw_fire_ext}"

    h.rreturn("scrub start")
    h.rreturn("scrub step -12.0")
    h.rreturn("scrub commit")
    h.wait(4)

    raw_fire_restored = str(h.data_get_entity("@e[tag=test92_cow,limit=1]", "Fire"))
    nums_res = re.findall(r"[-+]?\d+", raw_fire_restored.split(":")[-1])
    fire_res_val = int(nums_res[0]) if nums_res else 0
    assert fire_res_val > 20, f"Fire was not restored on rewind: {raw_fire_restored}"

    h.command("kill @e[tag=test92_cow]")
    h.command("setblock 0 67 2 minecraft:air")
    h.command("weather clear")
    h.wait(2)


def test_93_scrub_rapid_toggle_and_cancel_stability(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    for _ in range(5):
        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), f"Failed start in cycle: {res_s}"
        h.rreturn("scrub step -2.0")
        res_c = h.rreturn("scrub cancel")
        assert "cancelled" in str(res_c).lower(), f"Failed cancel in cycle: {res_c}"

    st = _parse_res(h.rreturn("scrub status"))
    assert not st.get("active", False), f"Scrub should not be active: {st}"

    h.command("kill @e[tag=test93_pig]")
    h.command("summon minecraft:pig 0.5 65.0 2.0 {Tags:['test93_pig'],Motion:[0.0,0.0,0.3],NoAI:0b}")
    h.wait(8)
    raw_pos = h.data_get_entity("@e[tag=test93_pig,limit=1]", "Pos")
    pos = _parse_pos(raw_pos)
    assert pos is not None and pos[2] > 2.05, f"Pig did not move, clock frozen: {raw_pos}"
    h.command("kill @e[tag=test93_pig]")
    h.wait(2)


def test_94_scrub_container_furnace_cook_time_rollback(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("setblock 2 65 0 minecraft:furnace[lit=true]{Items:[{Slot:0b,id:'minecraft:raw_iron',count:10},{Slot:1b,id:'minecraft:coal',count:4}],cooking_time_spent:80s,lit_time_remaining:120s}")
    h.wait(12)
    items_val = str(h.data_get_block(2, 65, 0, "Items"))
    assert "raw_iron" in items_val, f"Furnace raw_iron not set: {items_val}"

    h.command("setblock 2 65 0 minecraft:furnace[lit=false]{Items:[{Slot:2b,id:'minecraft:iron_ingot',count:10}],cooking_time_spent:0s,lit_time_remaining:0s}")
    h.wait(10)
    items_mut = str(h.data_get_block(2, 65, 0, "Items"))
    assert "raw_iron" not in items_mut, f"Furnace items not cleared: {items_mut}"

    h.rreturn("scrub start")
    h.rreturn("scrub step -12.0")
    h.rreturn("scrub commit")
    h.wait(4)

    items_rewound = str(h.data_get_block(2, 65, 0, "Items"))
    assert "raw_iron" in items_rewound, f"Furnace raw_iron was not restored on scrub rewind: {items_rewound}"

    h.command("setblock 2 65 0 minecraft:air")
    h.wait(2)


def test_95_scrub_redstone_lamp_power_toggle_rollback(h):
    _setup_scrub(h)
    try:
        h.tp(0.5, 65, 0.5)
        h.wait(10)

        h.command("setblock 2 65 1 minecraft:redstone_lamp")
        h.command("setblock 2 65 0 minecraft:redstone_block")
        h.wait(10)
        lamp_lit = h.block(2, 65, 1).get("block", "")
        assert "lit=true" in lamp_lit or "redstone_lamp" in lamp_lit, f"Lamp not powered: {lamp_lit}"
        lit_tick = _server_tick(h)

        h.command("setblock 2 65 0 minecraft:air")
        h.wait(10)
        lamp_unlit = h.block(2, 65, 1).get("block", "")
        assert "lit=false" in lamp_unlit or "air" in h.block(2, 65, 0).get("block", ""), f"Lamp power not removed: {lamp_unlit}"

        h.rreturn("scrub start")
        _scrub_seek_to_tick(h, lit_tick)
        h.rreturn("scrub commit")
        h.wait(4)

        assert "redstone_block" in h.block(2, 65, 0).get("block", ""), "Redstone block was not restored on scrub rewind!"
    finally:
        try:
            if h.rreturn("ui state").get("scrubbing"):
                h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("setblock 2 65 1 minecraft:air")
        h.command("setblock 2 65 0 minecraft:air")
        h.wait(2)


def test_96_scrub_mass_block_fill_and_restore(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("fill 1 65 1 3 67 3 minecraft:obsidian")
    h.wait(12)
    assert "obsidian" in h.block(2, 66, 2).get("block", ""), "Obsidian fill not placed"

    h.command("fill 1 65 1 3 67 3 minecraft:gold_block")
    h.wait(12)
    assert "gold_block" in h.block(2, 66, 2).get("block", ""), "Gold block fill not placed"

    h.rreturn("scrub start")
    h.rreturn("scrub step -14.0")
    h.rreturn("scrub commit")
    h.wait(4)

    assert "obsidian" in h.block(2, 66, 2).get("block", ""), "Obsidian fill volume was NOT restored on rewind!"
    h.command("fill 1 65 1 3 67 3 minecraft:air")
    h.wait(2)


def test_97_scrub_weather_rain_and_thunder_rollback(h):
    _setup_scrub(h)
    try:
        h.tp(0.5, 65, 0.5)
        h.wait(10)

        h.command("weather clear")
        st_clear = {}
        for _ in range(15):
            st_clear = _parse_res(h.rreturn("scrub status"))
            if st_clear.get("rain_level", 1.0) < 0.05:
                break
            h.wait(2)
        assert st_clear.get("rain_level", 0.0) < 0.1, f"Expected clear rain level: {st_clear}"
        clear_tick = int(st_clear.get("render_game_time") or _server_tick(h))

        h.command("weather thunder")
        st_rain = {}
        for _ in range(20):
            st_rain = _parse_res(h.rreturn("scrub status"))
            if st_rain.get("rain_level", 0.0) >= 0.2:
                break
            h.wait(2)
        assert st_rain.get("rain_level", 0.0) >= 0.2, f"Expected rain to ramp up before scrub: {st_rain}"

        h.rreturn("scrub start")
        _scrub_seek_to_tick(h, clear_tick)
        h.rreturn("scrub commit")
        h.wait(1)

        st_after = _parse_res(h.rreturn("scrub status"))
        assert st_after.get("rain_level", 0.0) < 0.1, f"Weather was not restored to clear: {st_after}"
    finally:
        try:
            if h.rreturn("ui state").get("scrubbing"):
                h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("weather clear")
        h.rreturn("scrub off")
        h.wait(2)


def test_98_scrub_flying_arrow_trajectory_rollback(h):
    _setup_scrub(h)
    try:
        h.tp(0.5, 65, 0.5)
        h.wait(10)

        h.command("kill @e[tag=test98_arrow]")
        h.wait(2)

        h.command("summon minecraft:arrow 0.5 70.0 0.5 {Tags:['test98_arrow'],Motion:[0.0,0.6,0.0]}")
        h.wait(6)
        t1 = _server_tick(h)
        raw_mid = h.data_get_entity("@e[tag=test98_arrow,limit=1]", "Pos")
        t2 = _server_tick(h)
        mid_tick = round((t1 + t2) / 2.0)
        pos_mid = _parse_pos(raw_mid)
        assert pos_mid is not None, f"Could not parse arrow mid Pos: {raw_mid}"

        h.wait(12)
        raw_late = h.data_get_entity("@e[tag=test98_arrow,limit=1]", "Pos")
        pos_late = _parse_pos(raw_late)

        h.rreturn("scrub start")
        _scrub_seek_to_tick(h, mid_tick)
        h.rreturn("scrub commit")
        h.wait(1)

        raw_rewound = h.data_get_entity("@e[tag=test98_arrow,limit=1]", "Pos")
        pos_rewound = _parse_pos(raw_rewound)
        assert pos_rewound is not None, f"Could not parse rewound arrow: {raw_rewound}"

        assert abs(pos_rewound[1] - pos_mid[1]) < 1.0, (
            f"Arrow trajectory did not rewind: rewound Y={pos_rewound[1]}, mid Y={pos_mid[1]}, late Y={pos_late[1] if pos_late else 'dead'}"
        )
    finally:
        try:
            if h.rreturn("ui state").get("scrubbing"):
                h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("kill @e[tag=test98_arrow]")
        h.wait(2)


def test_99_scrub_cursor_bounds_clamping(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.rreturn("scrub start")
    st = _parse_res(h.rreturn("scrub status"))
    assert st.get("active", False), f"Expected active scrub: {st}"
    min_t = st.get("min_tick", 0)
    anchor_t = st.get("anchor_tick", 0)

    h.rreturn("scrub step -9999.0")
    st_back = _parse_res(h.rreturn("scrub status"))
    curr_back = st_back.get("current_time", -1)
    assert abs(curr_back - min_t) < 0.1, f"Cursor did not clamp to min_tick: {curr_back} vs {min_t}"

    h.rreturn("scrub step 9999.0")
    st_fwd = _parse_res(h.rreturn("scrub status"))
    curr_fwd = st_fwd.get("current_time", -1)
    assert abs(curr_fwd - anchor_t) < 0.1, f"Cursor did not clamp to anchor_tick: {curr_fwd} vs {anchor_t}"

    h.rreturn("scrub cancel")
    h.wait(2)


def test_100_scrub_rewind_subcommand_full_cycle(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("setblock 1 65 1 minecraft:diamond_block")
    h.wait(16)
    assert "diamond_block" in h.block(1, 65, 1).get("block", ""), "Diamond block not placed"

    h.command("setblock 1 65 1 minecraft:air")
    h.wait(8)
    assert "air" in h.block(1, 65, 1).get("block", ""), "Diamond block was not broken"

    res = h.rreturn("scrub rewind_ticks 14")
    assert "scrubbed back" in str(res).lower(), f"Unexpected rewind response: {res}"
    h.wait(4)

    assert "diamond_block" in h.block(1, 65, 1).get("block", ""), "Diamond block was NOT restored by /rreturn scrub rewind_ticks!"

    h.command("setblock 1 65 1 minecraft:air")
    h.wait(2)


def test_101_scrub_dispenser_prng_selection_determinism(h):
    _setup_scrub(h)
    try:
        h.tp(0.5, 65, 0.5)
        h.wait(10)

        h.command("kill @e[type=item]")
        h.command(
            "setblock 2 65 0 minecraft:dispenser[facing=north]{Items:["
            "{Slot:0b,id:'minecraft:emerald',count:5}"
            "]}"
        )
        raw_init = ""
        for _ in range(15):
            raw_init = str(h.data_get_block(2, 65, 0, "Items"))
            if "emerald" in raw_init.lower() and ("count: 5" in raw_init.lower() or "count: 5b" in raw_init.lower()):
                break
            h.wait(2)
        assert "emerald" in raw_init.lower(), f"Dispenser items not initialized: {raw_init}"
        h.wait(2)
        pre_shot_tick = _server_tick(h)

        h.command("setblock 2 66 0 minecraft:redstone_block")
        for _ in range(15):
            if h.has_entity("@e[type=item,distance=..6]"):
                break
            h.wait(2)

        dropped_1 = str(h.data_get_entity("@e[type=item,limit=1,distance=..6]", "Item.id"))
        assert "emerald" in dropped_1, f"No emerald dispensed on first run: {dropped_1}"
        h.command("kill @e[type=item]")
        h.command("setblock 2 66 0 minecraft:air")
        h.wait(2)

        h.rreturn("scrub start")
        _scrub_seek_to_tick(h, pre_shot_tick)
        h.rreturn("scrub commit")

        raw_inv = str(h.data_get_block(2, 65, 0, "Items"))
        assert "count: 5" in raw_inv.lower() or "count: 5b" in raw_inv.lower(), (
            f"Dispenser items not restored: {raw_inv} (pre_shot_tick={pre_shot_tick})"
        )

        h.command("setblock 2 66 0 minecraft:redstone_block")
        for _ in range(15):
            if h.has_entity("@e[type=item,distance=..6]"):
                break
            h.wait(2)

        dropped_2 = str(h.data_get_entity("@e[type=item,limit=1,distance=..6]", "Item.id"))
        assert dropped_1 == dropped_2, (
            f"Dispenser output deviated across scrub: {dropped_1} vs {dropped_2}"
        )
    finally:
        try:
            if h.rreturn("ui state").get("scrubbing"):
                h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.command("kill @e[type=item]")
        h.command("setblock 2 65 0 minecraft:air")
        h.command("setblock 2 66 0 minecraft:air")
        h.wait(2)


def test_102_scrub_chest_loot_table_seed_determinism(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("setblock 2 65 2 minecraft:chest{LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:133742L}")
    h.wait(12)
    loot_tag = str(h.data_get_block(2, 65, 2, "LootTable"))
    assert "simple_dungeon" in loot_tag, f"LootTable not set: {loot_tag}"

    h.command("setblock 2 65 2 minecraft:gold_block")
    h.wait(10)
    assert "gold_block" in h.block(2, 65, 2).get("block", ""), "Gold block not placed"

    h.rreturn("scrub start")
    h.rreturn("scrub step -12.0")
    h.rreturn("scrub commit")
    h.wait(4)

    loot_restored = str(h.data_get_block(2, 65, 2, "LootTable"))
    seed_restored = str(h.data_get_block(2, 65, 2, "LootTableSeed"))
    assert "simple_dungeon" in loot_restored, f"LootTable was not restored on rewind: {loot_restored}"
    assert "133742" in seed_restored, f"LootTableSeed was not restored on rewind: {seed_restored}"

    h.command("setblock 2 65 2 minecraft:air")
    h.wait(2)


def test_103_scrub_tnt_fuse_and_deterministic_deflection(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("kill @e[tag=test103_tnt]")
    h.command("summon minecraft:tnt 0.5 66.0 0.5 {Tags:['test103_tnt'],Fuse:100s,Motion:[0.1,0.2,0.1]}")
    h.wait(8)
    assert h.has_entity("@e[tag=test103_tnt]"), "Primed TNT did not spawn"

    h.rreturn("scrub start")
    h.rreturn("scrub step -12.0")
    h.rreturn("scrub commit")
    h.wait(4)

    assert not h.has_entity("@e[tag=test103_tnt]"), "Primed TNT remained after scrub rewind!"


def test_104_scrub_villager_ai_schedule_determinism(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("kill @e[tag=test104_vil]")
    h.command("setblock 2 65 2 minecraft:lectern")
    h.command("summon minecraft:villager 0.5 65.0 2.0 {Tags:['test104_vil'],VillagerData:{profession:'minecraft:librarian',level:1}}")
    h.wait(15)
    assert h.has_entity("@e[tag=test104_vil]"), "Villager did not spawn"

    h.rreturn("scrub start")
    h.rreturn("scrub step -14.0")
    h.rreturn("scrub commit")
    h.wait(4)

    assert "air" in h.block(2, 65, 2).get("block", ""), "Lectern was not rolled back to air"
    assert not h.has_entity("@e[tag=test104_vil]"), "Villager was not rolled back"


def test_107_scrub_seamless_continuity_mobs_particles_and_cracks(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("kill @e[tag=test107_persistent]")
    h.command("kill @e[tag=test107_future]")
    h.wait(2)

    h.command("summon minecraft:cow 1.5 65.0 1.5 {Tags:['test107_persistent'],NoAI:1b}")
    h.wait(10)
    assert h.has_entity("@e[tag=test107_persistent]"), "Persistent cow did not spawn"

    cow_pos_before = _parse_pos(h.data_get_entity("@e[tag=test107_persistent,limit=1]", "Pos"))
    assert cow_pos_before is not None

    h.command("setblock 1 65 3 minecraft:stone")
    h.command("particle minecraft:flame 1.5 66.0 1.5 0.1 0.1 0.1 0.01 20")
    h.wait(10)

    h.command("summon minecraft:pig 2.5 65.0 2.5 {Tags:['test107_future'],NoAI:1b}")
    h.wait(8)
    assert h.has_entity("@e[tag=test107_future]"), "Future pig did not spawn"

    h.rreturn("scrub start")
    h.rreturn("scrub step -10.0")
    h.rreturn("scrub commit")
    h.wait(4)

    assert h.has_entity("@e[tag=test107_persistent]"), "Persistent mob disappeared or died after scrub commit!"
    cow_pos_after = _parse_pos(h.data_get_entity("@e[tag=test107_persistent,limit=1]", "Pos"))
    assert cow_pos_after is not None
    assert abs(cow_pos_after[0] - 1.5) < 0.2 and abs(cow_pos_after[2] - 1.5) < 0.2, (
        f"Cow position drifted unexpectedly: {cow_pos_after}"
    )

    assert not h.has_entity("@e[tag=test107_future]"), "Future mob was not pruned upon scrub commit!"

    h.command("kill @e[tag=test107_persistent]")
    h.command("setblock 1 65 3 minecraft:air")
    h.wait(2)


def test_108_scrub_villager_profession_and_mass_tnt_continuity(h):
    _setup_scrub(h)
    try:
        h.tp(0.5, 65, 0.5)
        h.wait(10)

        h.command("kill @e[tag=test108_vil]")
        h.wait(2)

        h.command("summon minecraft:villager 1.5 65.0 1.5 {VillagerData:{profession:\"minecraft:none\",level:1},Tags:['test108_vil'],NoAI:1b}")
        for _ in range(20):
            if h.has_entity("@e[tag=test108_vil]"):
                break
            h.wait(2)
        assert h.has_entity("@e[tag=test108_vil]"), "Villager did not spawn"
        prof_before = h.data_get_entity("@e[tag=test108_vil,limit=1]", "VillagerData.profession")
        assert "none" in prof_before.lower(), f"Expected unemployed villager, got {prof_before}"
        h.wait(2)
        unemployed_tick = _server_tick(h)

        h.command("data merge entity @e[tag=test108_vil,limit=1] {VillagerData:{profession:\"minecraft:farmer\",level:2}}")
        prof_mid = ""
        for _ in range(15):
            prof_mid = h.data_get_entity("@e[tag=test108_vil,limit=1]", "VillagerData.profession")
            if "farmer" in prof_mid.lower():
                break
            h.wait(2)
        assert "farmer" in prof_mid.lower(), f"Expected farmer villager, got {prof_mid}"

        h.command("fill ~2 ~ ~2 ~11 ~9 ~11 minecraft:tnt")
        tnt_block = {}
        for _ in range(15):
            tnt_block = h.block(2, 65, 2)
            if "tnt" in tnt_block.get("block", "").lower():
                break
            h.wait(2)
        assert "tnt" in tnt_block.get("block", "").lower(), f"Expected TNT block, got {tnt_block}"

        h.rreturn("scrub start")
        _scrub_seek_to_tick(h, unemployed_tick)
        h.rreturn("scrub commit")
        h.wait(2)

        assert h.has_entity("@e[tag=test108_vil]"), "Villager disappeared after scrub commit"
        prof_after = h.data_get_entity("@e[tag=test108_vil,limit=1]", "VillagerData.profession")
        assert "none" in prof_after.lower(), f"Expected villager profession reverted to none, got {prof_after}"
        lvl_after = h.data_get_entity("@e[tag=test108_vil,limit=1]", "VillagerData.level")
        assert "1" in lvl_after, f"Expected villager level 1, got {lvl_after}"

        block_restored = h.block(2, 65, 2)
        assert "tnt" not in block_restored.get("block", "").lower(), f"Expected TNT block removed, got {block_restored}"
    finally:
        try:
            if h.rreturn("ui state").get("scrubbing"):
                h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.command("kill @e[tag=test108_vil]")
        h.command("fill ~2 ~ ~2 ~11 ~9 ~11 minecraft:air")
        h.wait(2)


def test_109_scrub_commit_no_sprint_effect(h):
    _setup_scrub(h)
    h.command("effect clear @s")
    h.command("attribute @s minecraft:movement_speed base set 0.1")
    h.raw_send("options-set fovEffectScale 1.0")
    h.command("fill -2 64 -2 2 64 25 minecraft:stone")
    h.command("fill -2 65 -2 2 68 25 minecraft:air")
    h.command("tp @s 0.5 65.0 0.5 0 0")
    h.wait(10)

    try:
        h.raw_send("key w down")
        h.raw_send("key ctrl down")
        h.wait(12)
        started = h.state().get("player", {})
        assert started.get("sprinting", False), f"Player did not start sprinting: {started}"
        assert started.get("fov_modifier", 1.0) > 1.05, f"FOV did not expand while sprinting: {started}"
    finally:
        h.raw_send("key ctrl up")
        h.raw_send("key w up")
    h.wait(6)

    res_s = h.rreturn("scrub start")
    assert "started" in str(res_s).lower(), f"Scrub did not start: {res_s}"
    h.rreturn("scrub step -10.0")

    res_c = h.rreturn("scrub commit")
    assert "committed" in str(res_c).lower(), f"Scrub did not commit: {res_c}"

    p_after = h.state().get("player", {})
    assert not p_after.get("sprinting", False), f"Player still sprinting right after scrub commit: {p_after}"
    fov_after = p_after.get("fov_modifier", 1.0)
    assert fov_after <= 1.02, f"Expected normal FOV (<=1.02) right after scrub commit, got {fov_after}: {p_after}"

    h.wait(2)
    p_settled = h.state().get("player", {})
    assert not p_settled.get("sprinting", False), f"Player sprinting remained active after commit: {p_settled}"
    assert p_settled.get("fov_modifier", 1.0) <= 1.02, (
        f"Expected normal FOV after settling, got {p_settled.get('fov_modifier')}"
    )

    attr_res = str(h.command("attribute @s minecraft:movement_speed get"))
    nums = re.findall(r"[-+]?\d*\.\d+|\d+", attr_res)
    spd = float(nums[-1]) if nums else 0.0
    assert spd <= 0.105, f"Server movement_speed still includes sprinting modifier: {attr_res}"

    h.command("tp @s 0.5 65.0 0.5 0 0")
    h.wait(4)
    try:
        h.raw_send("key w down")
        h.raw_send("key ctrl down")
        h.wait(10)
        h.rreturn("scrub start")
    finally:
        h.raw_send("key ctrl up")
        h.raw_send("key w up")
    h.rreturn("scrub commit")
    p_anchor = h.state().get("player", {})
    assert not p_anchor.get("sprinting", False), f"Player sprinting remained active after anchor commit: {p_anchor}"
    assert p_anchor.get("fov_modifier", 1.0) <= 1.02, (
        f"Expected normal FOV after anchor commit, got {p_anchor.get('fov_modifier')}"
    )

    h.command("fill -2 64 -2 2 64 25 minecraft:air")
    h.tp(0.5, 65, 0.5)
    h.wait(2)


def test_110_scrub_commit_no_sound_channel_leak(h):
    """Verify repeated scrub commits do not duplicate ticking minecart channels and exhaust SoundEngine."""
    sock = Path(tempfile.gettempdir()) / f"rreturn_e2e_audio_110_{os.getpid()}.sock"
    if sock.exists():
        sock.unlink()
    player_dir = Path(tempfile.mkdtemp(prefix="rreturn_player_audio_"))
    world = f"rreturn_e2e_audio_110_{int(time.time())}"
    proc = launch_game(
        instance=h.instance,
        world=world,
        offscreen=True,
        socket_path=sock,
        player_dir=player_dir,
        audio=True,
    )
    ah = RReturnHarness(socket_path=sock, instance=h.instance, world=world)
    ah.proc = proc
    ah.player_dir = player_dir
    ah.launched_new_process = True
    ah.created_worlds.add(world)

    try:
        ah.connect(timeout=60, auto_launch=False)
        ah.wait_ready(timeout=60)
        ah.command("gamerule send_command_feedback true")
        ah.rreturn("dev on")
        ah.rreturn("scrub on")
        ah.command("fill -5 99 -5 5 99 5 minecraft:stone")
        ah.command("fill -5 100 -5 5 103 5 minecraft:air")
        ah.tp(0.5, 100.0, 0.5)
        ah.wait(6)

        ah.command("kill @e[tag=test110_cart]")
        for i in range(62):
            off_z = 3.5 + (i % 2)
            ah.command(f"summon minecraft:chest_minecart 0.5 100.0 {off_z} {{Tags:['test110_cart']}}")
        ah.wait(8)

        minecart_before = 0
        sounds_before = {}
        for _ in range(15):
            sounds_before = ah.status().get("sounds", {})
            events_before = dict(sounds_before.get("events", []))
            minecart_before = events_before.get("minecraft:entity.minecart.riding", 0)
            if minecart_before >= 55:
                break
            ah.wait(2)
        assert minecart_before >= 55, (
            f"Expected >=55 active minecart SoundEngine channels (audio enabled), got {sounds_before}"
        )

        ah.command("execute at @s run playsound minecraft:block.anvil.land master @s ~ ~ ~ 1.0 1.0")
        events_base = {}
        for _ in range(15):
            events_base = dict(ah.status().get("sounds", {}).get("events", []))
            if events_base.get("minecraft:block.anvil.land", 0) >= 1:
                break
            ah.wait(1)
        assert events_base.get("minecraft:block.anvil.land", 0) >= 1, (
            f"Baseline anvil sound failed to start before scrub: {events_base}"
        )
        ah.wait(12)

        for cycle in range(5):
            ah.wait(10)
            res_s = ah.rreturn("scrub start")
            assert "started" in str(res_s).lower(), f"Cycle {cycle}: failed to start scrub: {res_s}"
            ah.rreturn("scrub step -3.0")
            res_c = ah.rreturn("scrub commit")
            assert "committed" in str(res_c).lower(), f"Cycle {cycle}: failed to commit scrub: {res_c}"
            ah.wait(4)

        st_after = ah.status()
        sounds_after = st_after.get("sounds", {})
        events_after = dict(sounds_after.get("events", []))
        minecart_after = events_after.get("minecraft:entity.minecart.riding", 0)
        cli_carts_after = len(st_after.get("carts", []))
        used_after = sounds_after.get("used", [0, 0])

        assert minecart_after <= cli_carts_after, (
            f"Minecart sound channels leaked across scrub commits: channels={minecart_after}, client_carts={cli_carts_after}, sounds={sounds_after}"
        )
        assert used_after[0] < 150, (
            f"Static SoundEngine channels grew abnormally (pool exhaustion risk): used={used_after}, sounds={sounds_after}"
        )

        ah.command("execute at @s run playsound minecraft:block.anvil.land master @s ~ ~ ~ 1.0 1.0")
        ah.wait(1)
        st_post = ah.status()
        events_post = dict(st_post.get("sounds", {}).get("events", []))
        assert events_post.get("minecraft:block.anvil.land", 0) >= 1, (
            f"Game sound stopped working after scrub commits! sounds={st_post.get('sounds')}"
        )
    finally:
        try:
            ah.exit_to_title(timeout=30)
            ah.raw_send(f"world-delete {world} --confirm")
        except Exception:
            pass
        try:
            ah.quit()
        except Exception:
            pass
        ah.close()
        if ah.proc is not None:
            try:
                ah.proc.wait(timeout=15)
            except Exception:
                try:
                    ah.proc.kill()
                except Exception:
                    pass
            ah.proc = None
        if sock.exists():
            sock.unlink(missing_ok=True)
        world_dir = default_saves_dir(h.instance) / world
        if world_dir.is_dir():
            shutil.rmtree(world_dir, ignore_errors=True)
        if player_dir.is_dir():
            shutil.rmtree(player_dir, ignore_errors=True)


def _query_gametime(h):
    st = _parse_res(h.rreturn("scrub status"))
    if st.get("enabled") and int(st.get("server_max_tick", 0)) > 0:
        return int(st["server_max_tick"])
    res = h.command("time query gametime")
    for line in res.get("chat", []):
        m = re.search(r"(?:the time is|время|time)\D+(\d+)", str(line), re.I)
        if m:
            return int(m.group(1))
    raise AssertionError(f"Failed to parse gametime from: {res} (scrub status={st})")


def test_123_scrub_mass_tnt_disk_persistence_on_reopen(h):
    """Scrubbing back from mass TNT explosion & chest mutation must persist restored chunks to disk across world exit and reopen."""
    orig_world = h.world
    w_test = f"rreturn_e2e_tnt_persist_{int(time.time())}"

    try:
        h.open_world(w_test, seed=12345, mode="creative")
        h.rreturn("dev on")
        h.rreturn("scrub on")
        h.command("gamerule send_command_feedback true")

        h.command("fill -10 62 -10 20 64 20 minecraft:stone")
        h.command("fill -10 65 -10 20 90 20 minecraft:air")
        h.command("tp @s 0.5 78.0 -8.0")
        h.wait(10)

        h.command("fill -5 65 -5 5 75 5 minecraft:tnt")
        h.command("setblock 12 65 0 minecraft:chest{Items:[{Slot:0b,id:\"minecraft:diamond\",count:8}]}")
        h.wait(25)

        t_step2 = _query_gametime(h)
        assert "tnt" in h.block(0, 70, 0).get("block", ""), f"Center TNT missing at step 2: {h.block(0, 70, 0)}"
        assert "stone" in h.block(0, 64, 0).get("block", ""), f"Center floor missing at step 2: {h.block(0, 64, 0)}"

        h.command("data remove block 12 65 0 Items")
        h.command("setblock 0 76 0 minecraft:redstone_block")

        h.wait(90)
        for _ in range(15):
            if not h.has_entity("@e[type=minecraft:tnt]"):
                break
            h.wait(10)
        assert not h.has_entity("@e[type=minecraft:tnt]"), "Primed TNT did not finish exploding in time"
        h.wait(6)

        assert "tnt" not in h.block(0, 70, 0).get("block", ""), f"Center TNT did not explode: {h.block(0, 70, 0)}"
        assert "stone" not in h.block(0, 64, 0).get("block", ""), (
            f"Center stone floor survived TNT blast: {h.block(0, 64, 0)}"
        )

        h.save()
        h.wait(6)

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), f"Failed to start scrub: {res_s}"
        st_scrub = _parse_res(h.rreturn("scrub status"))
        anchor_tick = int(st_scrub.get("anchor_tick", 0))
        delta = t_step2 - anchor_tick
        assert delta < 0, f"Invalid target delta {delta} (t_step2={t_step2}, anchor={anchor_tick})"

        h.rreturn(f"scrub seek_ticks {delta}")
        h.wait(2)
        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), f"Failed to commit scrub: {res_c}"
        h.wait(10)

        ram_checks = [
            ((0, 70, 0), "minecraft:tnt"),
            ((-5, 65, -5), "minecraft:tnt"),
            ((5, 75, 5), "minecraft:tnt"),
            ((-5, 65, 5), "minecraft:tnt"),
            ((5, 65, -5), "minecraft:tnt"),
            ((0, 76, 0), "minecraft:air"),
            ((0, 64, 0), "minecraft:stone"),
            ((-1, 64, -1), "minecraft:stone"),
            ((-5, 64, -5), "minecraft:stone"),
            ((5, 64, 5), "minecraft:stone"),
        ]
        for (bx, by, bz), want in ram_checks:
            got = h.block(bx, by, bz).get("block", "")
            assert want in got, f"RAM mismatch right after commit at {(bx, by, bz)}: expected {want}, got {got}"
        chest_ram = str(h.data_get_block(12, 65, 0, "Items"))
        assert "diamond" in chest_ram.lower(), f"Chest diamonds missing in RAM after commit: {chest_ram}"

        assert h.exit_to_title(timeout=30), "Failed to exit world to title"
        h.open_world(w_test, seed=12345, mode="creative")
        h.wait(6)

        for (bx, by, bz), want in ram_checks:
            got = h.block(bx, by, bz).get("block", "")
            assert want in got, f"Disk mismatch after reopen at {(bx, by, bz)}: expected {want}, got {got}"
        chest_disk = str(h.data_get_block(12, 65, 0, "Items"))
        assert "diamond" in chest_disk.lower(), f"Chest diamonds lost on disk after reopen: {chest_disk}"
    finally:
        try:
            h.rreturn("scrub off")
        except Exception:
            pass
        h.exit_to_title(timeout=30)
        try:
            h.raw_send(f"world-delete {w_test} --confirm")
        except Exception:
            pass
        world_dir = default_saves_dir(h.instance) / w_test
        if world_dir.is_dir():
            shutil.rmtree(world_dir, ignore_errors=True)
        if orig_world and orig_world != w_test:
            h.open_world(orig_world, seed=12345)


def test_128_scrub_live_tnt_preview_multi_chunk_block_restoration(h):
    """Live backward/forward scrubbing from a 11x11x11 TNT blast must restore all crater & TNT blocks on client preview even under SetTime jitter."""
    _setup_scrub(h)
    try:
        h.command("gamemode creative")
        h.command("fill -10 62 -10 10 64 10 minecraft:stone")
        h.command("fill -10 65 -10 10 85 10 minecraft:air")
        h.tp(0.5, 76.0, -8.5)
        h.wait(8)

        h.command("fill -5 65 -5 5 75 5 minecraft:tnt")
        h.wait(12)

        ready_checks = [
            ((-5, 64, -5), "minecraft:stone"),
            ((-1, 64, -1), "minecraft:stone"),
            ((0, 64, 0), "minecraft:stone"),
            ((5, 64, 5), "minecraft:stone"),
            ((-2, 63, -2), "minecraft:stone"),
            ((2, 63, 2), "minecraft:stone"),
            ((-5, 65, -5), "minecraft:tnt"),
            ((0, 70, 0), "minecraft:tnt"),
            ((5, 75, 5), "minecraft:tnt"),
            ((-5, 65, 5), "minecraft:tnt"),
            ((5, 65, -5), "minecraft:tnt"),
        ]
        for (bx, by, bz), want in ready_checks:
            got = h.block(bx, by, bz).get("block", "")
            assert want in got, f"Initial setup mismatch at {(bx, by, bz)}: expected {want}, got {got}"
        assert "air" in h.block(0, 76, 0).get("block", ""), "Expected igniter slot empty before TNT ignition"

        t_tnt_ready = max(_query_gametime(h), int(_parse_res(h.rreturn("scrub status")).get("render_game_time", 0)))
        h.wait(3)
        h.command("setblock 0 76 0 minecraft:redstone_block")
        h.wait(90)
        for _ in range(15):
            if not h.has_entity("@e[type=minecraft:tnt]"):
                break
            h.wait(10)
        assert not h.has_entity("@e[type=minecraft:tnt]"), "TNT did not finish detonating"
        h.wait(8)

        crater_points = [
            (-5, 65, -5),
            (0, 70, 0),
            (5, 75, 5),
            (-1, 64, -1),
            (0, 64, 0),
            (-2, 63, -2),
        ]
        for bx, by, bz in crater_points:
            got = h.block(bx, by, bz).get("block", "")
            assert "air" in got, f"Expected crater air at {(bx, by, bz)} before scrub, got {got}"

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), f"Failed to start scrub: {res_s}"
        st_scrub = _parse_res(h.rreturn("scrub status"))
        anchor_tick = int(st_scrub.get("anchor_tick", 0))
        delta_ready = t_tnt_ready - anchor_tick
        assert delta_ready < -80, (
            f"Unexpectedly small rewind span {delta_ready} (t_tnt_ready={t_tnt_ready}, status={st_scrub})"
        )

        h.rreturn("scrub step -30.0")
        st_mid = _parse_res(h.rreturn("scrub status"))
        curr_mid = float(st_mid.get("current_time", anchor_tick))
        seek_rem = t_tnt_ready - round(curr_mid)
        h.rreturn(f"scrub seek_ticks {seek_rem}")
        h.wait(2)
        st_at_ready = _parse_res(h.rreturn("scrub status"))

        for (bx, by, bz), want in ready_checks:
            got = h.block(bx, by, bz).get("block", "")
            assert want in got, (
                f"Live scrub preview missed block at {(bx, by, bz)} (t_tnt_ready={t_tnt_ready}, status={st_at_ready}): expected {want}, got {got}"
            )
        got_igniter = h.block(0, 76, 0).get("block", "")
        assert "air" in got_igniter, f"Igniter redstone block remained in preview: {got_igniter}"

        fwd_delta = anchor_tick - round(float(st_at_ready.get("current_time", t_tnt_ready)))
        h.rreturn(f"scrub seek_ticks {fwd_delta}")
        h.wait(2)
        for bx, by, bz in crater_points:
            got = h.block(bx, by, bz).get("block", "")
            assert "air" in got, f"Forward scrub preview did not re-apply crater at {(bx, by, bz)}: got {got}"

        st_crater = _parse_res(h.rreturn("scrub status"))
        back_delta2 = t_tnt_ready - round(float(st_crater.get("current_time", anchor_tick)))
        h.rreturn(f"scrub seek_ticks {back_delta2}")
        h.wait(1)
        for (bx, by, bz), want in ready_checks:
            got = h.block(bx, by, bz).get("block", "")
            assert want in got, f"Second backward preview mismatch at {(bx, by, bz)}: expected {want}, got {got}"

        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), f"Failed to commit scrub: {res_c}"
        h.wait(6)

        for (bx, by, bz), want in ready_checks:
            got = h.block(bx, by, bz).get("block", "")
            assert want in got, f"Post-commit block mismatch at {(bx, by, bz)}: expected {want}, got {got}"
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("kill @e[type=!player]")
        h.command("fill -10 65 -10 10 85 10 minecraft:air")
        h.command("fill -10 64 -10 10 64 10 minecraft:stone")
        h.rreturn("scrub off")
        h.wait(2)


def test_129_scrub_mob_species_villager_tp_and_dead_resurrection(h):
    """Scrubbing back before TP -> forward to villagers, dead mob resurrection, and post-commit spawns must preserve exact client mob species & visuals."""
    _setup_scrub(h)
    try:
        h.command("gamerule spawn_mobs false")
        h.command("kill @e[type=!player]")
        h.wait(4)

        def _client_mobs(radius=24):
            return [e for e in h.entities(radius).get("entities", []) if e.get("kind") == "mob"]

        h.command("forceload remove all")
        h.tp(240.5, 65.0, 236.5)
        h.command("fill 234 64 234 246 64 246 minecraft:stone")
        h.command("fill 234 65 234 246 72 246 minecraft:air")
        h.command(
            'summon minecraft:villager 238.5 65.0 240.5 {NoAI:1b,Tags:["t129_v1"],VillagerData:{type:"minecraft:savanna",profession:"minecraft:librarian",level:3}}'
        )
        h.command(
            'summon minecraft:villager 240.5 65.0 240.5 {NoAI:1b,Tags:["t129_v2"],VillagerData:{type:"minecraft:desert",profession:"minecraft:armorer",level:2}}'
        )
        h.command(
            'summon minecraft:villager 242.5 65.0 240.5 {NoAI:1b,Age:-24000,Tags:["t129_v3"],VillagerData:{type:"minecraft:snow",profession:"minecraft:none",level:1}}'
        )
        h.wait(6)

        h.command("fill -6 64 -6 8 64 8 minecraft:stone")
        h.command("fill -6 65 -6 8 72 8 minecraft:air")
        h.tp(0.5, 65.0, 0.5)
        h.wait(20)
        h.command('summon minecraft:sheep 1.5 65.0 2.5 {NoAI:1b,Tags:["t129_origin"]}')
        h.command('summon minecraft:sheep 2.5 65.0 2.5 {NoAI:1b,Tags:["t129_origin"]}')
        h.command('summon minecraft:pig 3.5 65.0 2.5 {NoAI:1b,Tags:["t129_origin"]}')
        h.wait(8)

        pre_mobs = _client_mobs(16)
        pre_types = [e.get("type") for e in pre_mobs]
        assert pre_types.count("minecraft:sheep") == 2 and pre_types.count("minecraft:pig") == 1, (
            f"Expected initial sheep+pig near origin, got {pre_mobs}"
        )
        t_before_tp = _query_gametime(h)

        h.tp(240.5, 65.0, 236.5)
        h.wait(12)
        t_at_villagers = _query_gametime(h)

        vil_mobs = [e for e in _client_mobs(24) if e.get("type") == "minecraft:villager"]
        assert len(vil_mobs) == 3, f"Expected 3 client villagers after TP, got {_client_mobs(24)}"

        def _assert_villager_visuals(mobs_list, label):
            vils = [e for e in mobs_list if e.get("type") == "minecraft:villager"]
            non_vils_other = [
                e.get("type")
                for e in mobs_list
                if e.get("type") not in ("minecraft:villager", "minecraft:cow")
            ]
            assert len(vils) == 3 and not non_vils_other, (
                f"{label}: expected 3 villagers without swapped species, got {mobs_list}"
            )
            details = [
                (
                    v.get("villager", {}).get("type"),
                    v.get("villager", {}).get("profession"),
                    v.get("villager", {}).get("level"),
                    bool(v.get("baby", False)),
                )
                for v in vils
            ]
            assert ("savanna", "librarian", 3, False) in details, (
                f"{label}: missing savanna librarian lvl3 in {details}"
            )
            assert ("desert", "armorer", 2, False) in details, (
                f"{label}: missing desert armorer lvl2 in {details}"
            )
            assert any(t == "snow" and b is True for (t, _, _, b) in details), (
                f"{label}: missing snow baby villager in {details}"
            )

        _assert_villager_visuals(_client_mobs(24), "Baseline after TP")

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), f"Failed to start scrub: {res_s}"
        anchor_tick = int(_parse_res(h.rreturn("scrub status")).get("anchor_tick", 0))
        d_before_tp = t_before_tp - anchor_tick
        d_at_vil = t_at_villagers - anchor_tick
        assert d_before_tp < d_at_vil <= 0, f"Invalid deltas: {d_before_tp}, {d_at_vil}"

        h.rreturn(f"scrub seek_ticks {d_before_tp}")
        h.wait(1)
        back_mobs = _client_mobs(16)
        back_types = [e.get("type") for e in back_mobs]
        assert back_types.count("minecraft:sheep") == 2 and back_types.count("minecraft:pig") == 1, (
            f"Scrub back before TP lost sheep/pig: {back_mobs}"
        )
        assert back_types.count("minecraft:villager") == 0, (
            f"Scrub back before TP leaked villagers: {back_mobs}"
        )

        h.rreturn(f"scrub seek_ticks {t_at_villagers - t_before_tp}")
        h.wait(1)
        _assert_villager_visuals(_client_mobs(24), "Live forward scrub to villagers")

        res_can = h.rreturn("scrub cancel")
        assert "cancel" in str(res_can).lower(), f"Failed to cancel scrub: {res_can}"
        h.wait(4)

        h.command('summon minecraft:cow 239.5 65.0 238.5 {NoAI:1b,Tags:["t129_cow"]}')
        h.wait(6)
        t_cow_alive = _query_gametime(h)
        assert any(e.get("type") == "minecraft:cow" for e in _client_mobs(24)), (
            f"Cow not visible before kill: {_client_mobs(24)}"
        )

        h.command("kill @e[tag=t129_cow]")
        h.wait(28)
        assert not any(e.get("type") == "minecraft:cow" for e in _client_mobs(24)), (
            f"Killed cow still on client after 28t: {_client_mobs(24)}"
        )

        res_s2 = h.rreturn("scrub start")
        assert "started" in str(res_s2).lower(), f"Failed to start scrub 2: {res_s2}"
        anchor2 = int(_parse_res(h.rreturn("scrub status")).get("anchor_tick", 0))
        h.rreturn(f"scrub seek_ticks {t_cow_alive - anchor2}")
        h.wait(1)

        resurrected_mobs = _client_mobs(24)
        cows = [e for e in resurrected_mobs if e.get("type") == "minecraft:cow"]
        assert len(cows) == 1 and float(cows[0].get("health", 0.0)) > 0.0, (
            f"Resurrected cow broken on client preview: {resurrected_mobs}"
        )
        _assert_villager_visuals(resurrected_mobs, "Live scrub at cow resurrection")

        res_c2 = h.rreturn("scrub commit")
        assert "committed" in str(res_c2).lower(), f"Failed to commit scrub 2: {res_c2}"
        h.wait(6)
        assert h.has_entity("@e[type=minecraft:cow,tag=t129_cow]"), "Committed cow missing on server"

        h.command('summon minecraft:chicken 237.5 65.0 238.5 {NoAI:1b,Tags:["t129_post"]}')
        h.command('summon minecraft:zombie 241.5 65.0 238.5 {NoAI:1b,Tags:["t129_post"]}')
        h.wait(8)
        t_post = _query_gametime(h)
        post_types = [e.get("type") for e in _client_mobs(24)]
        assert (
            post_types.count("minecraft:chicken") == 1
            and post_types.count("minecraft:zombie") == 1
            and post_types.count("minecraft:cow") == 1
            and post_types.count("minecraft:villager") == 3
        ), f"Post-commit spawn/species collision detected: {_client_mobs(24)}"

        h.rreturn("scrub start")
        anchor3 = int(_parse_res(h.rreturn("scrub status")).get("anchor_tick", 0))
        h.rreturn(f"scrub seek_ticks {t_cow_alive - anchor3}")
        h.wait(1)
        mid3 = _client_mobs(24)
        mid3_types = [e.get("type") for e in mid3]
        assert (
            mid3_types.count("minecraft:cow") == 1
            and mid3_types.count("minecraft:chicken") == 0
            and mid3_types.count("minecraft:zombie") == 0
        ), f"Scrub back before post-commit spawn wrong: {mid3}"
        _assert_villager_visuals(mid3, "Post-commit backward scrub")

        h.rreturn(f"scrub seek_ticks {t_post - t_cow_alive}")
        h.wait(1)
        fwd3 = _client_mobs(24)
        fwd3_types = [e.get("type") for e in fwd3]
        assert (
            fwd3_types.count("minecraft:chicken") == 1
            and fwd3_types.count("minecraft:zombie") == 1
            and fwd3_types.count("minecraft:cow") == 1
            and fwd3_types.count("minecraft:villager") == 3
        ), f"Scrub forward after commit swapped species: {fwd3}"
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("kill @e[type=!player]")
        h.command("fill 234 64 234 246 72 246 minecraft:air")
        h.tp(0.5, 65.0, 0.5)
        h.command("kill @e[type=!player]")
        h.rreturn("scrub off")
        h.wait(2)


def test_140_scrub_seamless_hand_swing_and_block_breaking_continuity(h):
    _setup_scrub(h)
    try:
        h.command("gamemode survival @s")
        h.command("clear @s")
        h.command("fill -2 64 -2 4 64 6 minecraft:stone")
        h.command("fill -2 65 -2 4 69 6 minecraft:air")
        h.command("setblock 0 65 3 minecraft:oak_log")
        h.tp(0.5, 65.0, 0.5)
        h.raw_send("look 0 22")
        for _ in range(25):
            st_aim = h.state()
            tgt = st_aim.get("looking_at", {}).get("block") or {}
            if (
                st_aim.get("gamemode") == "survival"
                and tgt.get("pos") == [0, 65, 3]
                and "oak_log" in str(tgt.get("id", ""))
            ):
                break
            h.wait(1)

        # Part A: Hold LMB to break block partially, scrub back mid-break,
        # commit with LMB held, verify T+0 exact match and T+N seamless advance.
        t_start_mine = _server_tick(h)
        h.raw_send("mouse left down")
        mid_break_tick = None
        for _ in range(20):
            h.wait(1)
            snap_m = _parse_res(h.rreturn("scrub continuity"))
            sh_m = snap_m.get("hand", {})
            prog_m = float(sh_m.get("mining_progress", 0.0))
            if sh_m.get("mining", False) and 0.15 <= prog_m <= 0.65:
                mid_break_tick = int(snap_m.get("game_time", 0))
                break
        h.rreturn("scrub start")
        h.raw_send("mouse left up")
        if mid_break_tick is not None:
            _scrub_seek_to_tick(h, mid_break_tick)
        else:
            anchor_a = int(_parse_res(h.rreturn("scrub status")).get("anchor_tick", 0))
            for cand_a in range(max(t_start_mine, anchor_a - 40), anchor_a + 1):
                _scrub_seek_to_tick(h, cand_a)
                snap_a = _parse_res(h.rreturn("scrub continuity"))
                sh_a = snap_a.get("hand", {})
                if sh_a.get("mining", False) and 0.10 < float(sh_a.get("mining_progress", 0.0)) < 0.85:
                    break
        prev = _parse_res(h.rreturn("scrub continuity"))
        prev_hand = prev.get("hand", {})
        assert prev_hand.get("swinging", False), f"Expected mid-swing in preview: {prev}"
        assert prev_hand.get("swing_ticks", 0) > 0, f"Expected non-zero swing_ticks in preview: {prev}"
        assert prev_hand.get("mining", False), f"Expected active mining in preview: {prev}"
        prev_prog = float(prev_hand.get("mining_progress", 0.0))
        assert 0.05 < prev_prog < 0.9, f"Unexpected mid-break preview progress {prev_prog}: {prev}"

        h.raw_send("mouse left down")
        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), f"Commit failed: {res_c}"

        c0 = _parse_res(h.rreturn("scrub continuity_commit"))
        c0_hand = c0.get("hand", {})
        assert c0_hand.get("swinging", False), f"Hand swing snapped to idle at commit T+0: {c0}"
        assert c0_hand.get("swing_ticks") == prev_hand.get("swing_ticks"), (
            f"swing_ticks jumped at commit T+0: preview={prev_hand}, commit={c0_hand}"
        )
        assert abs(float(c0_hand.get("swing_anim", 0.0)) - float(prev_hand.get("swing_anim", 0.0))) < 1e-4, (
            f"swing_anim snapped at commit T+0: preview={prev_hand}, commit={c0_hand}"
        )
        assert c0_hand.get("remote_is_destroying", False), f"remote_is_destroying dropped at commit T+0: {c0}"
        c0_done = float(c0_hand.get("remote_done", 0.0))
        assert abs(c0_done - prev_prog) < 1e-4, (
            f"remote destroying progress reset at commit T+0: preview={prev_prog}, commit={c0_hand}"
        )

        h.wait(1)
        c_live = _parse_res(h.rreturn("scrub continuity"))
        c_hand = c_live.get("hand", {})
        dc = int(c_live.get("client_ticks", 0)) - int(c0.get("client_ticks", 0))
        assert dc >= 1, f"Client ticks did not advance after commit: c0={c0}, live={c_live}"
        assert c_hand.get("remote_is_destroying", False), f"Mining stopped after commit: {c_live}"
        assert c_hand.get("mining_ticks") == prev_hand.get("mining_ticks", 0) + dc, (
            f"mining_ticks did not increment by +{dc}: prev={prev_hand}, c0={c0_hand}, live={c_hand}"
        )
        expected_done = prev_prog + (dc / 60.0)
        assert abs(float(c_hand.get("remote_done", 0.0)) - expected_done) < 0.02, (
            f"Mining speed stalled or penalized (on_ground lost?): expected ~{expected_done:.4f}, got {c_hand}"
        )

        # Keep holding until block finishes breaking seamlessly.
        broke = False
        for _ in range(60):
            h.wait(2)
            block_res = str(h.command("execute if block 0 65 3 minecraft:air")).lower()
            if "test passed" in block_res:
                broke = True
                break
        assert broke, "Oak log failed to finish breaking after seamless commit"
    finally:
        try:
            h.raw_send("mouse left up")
        except Exception:
            pass
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("gamemode creative @s")
        h.command("fill 0 65 3 0 65 3 minecraft:air")
        h.rreturn("scrub off")
        h.wait(2)

    # Part B: Mid-swing in air without holding LMB smoothly finishes remaining swing.
    _setup_scrub(h)
    try:
        h.tp(0.5, 65.0, 0.5)
        h.raw_send("look 0 -10")
        h.wait(6)
        t_before_click = _server_tick(h)
        h.raw_send("mouse left click")
        h.wait(8)

        h.rreturn("scrub start")
        st_b = _parse_res(h.rreturn("scrub status"))
        min_b = int(st_b.get("min_tick", t_before_click))
        anchor = int(st_b.get("anchor_tick", 0))
        search_start = max(min_b, t_before_click)
        t_mid = None
        prev_full = None
        for cand in range(search_start, anchor + 1):
            _scrub_seek_to_tick(h, cand)
            snap = _parse_res(h.rreturn("scrub continuity"))
            sh = snap.get("hand", {})
            if sh.get("swinging", False) and 1 <= sh.get("swing_ticks", 0) <= 3:
                t_mid = cand
                prev_full = snap
                break
        assert t_mid is not None and prev_full is not None, (
            f"Expected mid-swing during air click in [{search_start}..{anchor}]: {_parse_res(h.rreturn('scrub continuity'))}"
        )
        prev = prev_full.get("hand", {})
        assert prev.get("swinging", False) and 1 <= prev.get("swing_ticks", 0) <= 4, (
            f"Expected early/mid-swing before commit: {prev}"
        )
        h.rreturn("scrub commit")

        c0_full = _parse_res(h.rreturn("scrub continuity_commit"))
        c0 = c0_full.get("hand", {})
        assert c0.get("swinging", False), f"Air swing snapped off at commit T+0: {c0}"
        assert c0.get("swing_ticks") == prev.get("swing_ticks"), (
            f"Air swing ticks changed at commit T+0: prev={prev}, commit={c0}"
        )
        assert abs(float(c0.get("swing_anim", 0.0)) - float(prev.get("swing_anim", 0.0))) < 1e-4, (
            f"Air swing anim changed at commit T+0: prev={prev}, commit={c0}"
        )
        c_live_full = _parse_res(h.rreturn("scrub continuity"))
        c_live = c_live_full.get("hand", {})
        dc = int(c_live_full.get("client_ticks", 0)) - int(c0_full.get("client_ticks", 0))
        expected_next = prev.get("swing_ticks", 0) + dc
        dur = prev.get("swing_duration", 6)
        if 0 < dc and expected_next < dur:
            assert c_live.get("swinging", False) and c_live.get("swing_ticks") == expected_next, (
                f"Air swing did not advance cleanly on T+{dc}: expected {expected_next}, got {c_live}"
            )
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.wait(2)


def test_141_scrub_seamless_mob_animation_and_resurrection_continuity(h):
    _setup_scrub(h)
    try:
        h.command("kill @e[type=!player]")
        h.command("fill 16 64 16 26 64 26 minecraft:stone")
        h.command("fill 16 65 16 26 69 26 minecraft:air")
        h.command("fill 16 65 16 26 67 16 minecraft:glass")
        h.command("fill 16 65 26 26 67 26 minecraft:glass")
        h.command("fill 16 65 16 16 67 26 minecraft:glass")
        h.command("fill 26 65 16 26 67 26 minecraft:glass")
        h.tp(21.5, 68.0, 21.5)
        h.wait(4)

        h.command('summon minecraft:cow 19.5 65.0 21.5 {NoAI:0b,Tags:["t141_alive"]}')
        h.command('summon minecraft:sheep 22.5 65.0 21.5 {NoAI:0b,Tags:["t141_dead"]}')
        h.wait(4)
        d1 = str(h.command("damage @e[tag=t141_alive,limit=1] 1 minecraft:player_attack by @s"))
        d2 = str(h.command("damage @e[tag=t141_dead,limit=1] 1 minecraft:player_attack by @s"))
        assert "applied" in d1.lower() or "1" in d1, f"Cow damage command failed: {d1}"
        assert "applied" in d2.lower() or "1" in d2, f"Sheep damage command failed: {d2}"
        h.wait(20)

        def _in_pen(m):
            pos = m.get("pos", [0.0, 0.0, 0.0])
            return 15.0 <= pos[0] <= 27.0 and 15.0 <= pos[2] <= 27.0

        t_alive = _query_gametime(h)
        h.wait(2)
        h.command("kill @e[tag=t141_dead]")
        h.wait(28)
        assert not h.has_entity("@e[tag=t141_dead]"), "Expected sheep to die before scrub"
        pre_scrub = _parse_res(h.rreturn("scrub continuity"))
        assert not any(m.get("kind") == "minecraft:sheep" and _in_pen(m) for m in pre_scrub.get("mobs", [])), (
            f"Pen sheep still on client before scrub: {pre_scrub}"
        )

        h.rreturn("scrub start")
        anchor = int(_parse_res(h.rreturn("scrub status")).get("anchor_tick", 0))
        h.rreturn(f"scrub seek_ticks {t_alive - anchor}")
        prev = _parse_res(h.rreturn("scrub continuity"))
        prev_cows = [m for m in prev.get("mobs", []) if m.get("kind") == "minecraft:cow" and _in_pen(m)]
        prev_sheep = [m for m in prev.get("mobs", []) if m.get("kind") == "minecraft:sheep" and _in_pen(m)]
        assert len(prev_cows) == 1 and len(prev_sheep) == 1, f"Missing pen mobs in preview: {prev}"
        cow_prev, sheep_prev = prev_cows[0], prev_sheep[0]
        assert cow_prev.get("age", 0) >= 15 and sheep_prev.get("age", 0) >= 15, (
            f"Mob age too small in preview: {prev_cows + prev_sheep}"
        )
        assert float(cow_prev.get("limb_pos", 0.0)) > 0.2 and float(sheep_prev.get("limb_pos", 0.0)) > 0.2, (
            f"Expected panicking mobs to have active limb_pos > 0.2: {prev_cows + prev_sheep}"
        )

        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), f"Commit failed: {res_c}"

        c0 = _parse_res(h.rreturn("scrub continuity_commit"))
        c0_cows = [m for m in c0.get("mobs", []) if m.get("kind") == "minecraft:cow" and _in_pen(m)]
        c0_sheep = [m for m in c0.get("mobs", []) if m.get("kind") == "minecraft:sheep" and _in_pen(m)]
        assert len(c0_cows) == 1 and len(c0_sheep) == 1, f"Pen mobs missing at T+0 commit: {c0}"
        assert c0_cows[0].get("age") == cow_prev.get("age"), (
            f"Cow age jumped at T+0: prev={cow_prev}, commit={c0_cows[0]}"
        )
        assert c0_sheep[0].get("age") == sheep_prev.get("age"), (
            f"Sheep age jumped at T+0: prev={sheep_prev}, commit={c0_sheep[0]}"
        )
        assert abs(float(c0_cows[0].get("limb_pos", 0.0)) - float(cow_prev.get("limb_pos", 0.0))) < 1e-4, (
            f"Cow limb_pos snapped at T+0: prev={cow_prev}, commit={c0_cows[0]}"
        )
        assert abs(float(c0_sheep[0].get("limb_pos", 0.0)) - float(sheep_prev.get("limb_pos", 0.0))) < 1e-4, (
            f"Sheep limb_pos snapped at T+0: prev={sheep_prev}, commit={c0_sheep[0]}"
        )

        # Wait through server AddEntity resurrection packet burst and subsequent ticks.
        h.wait(4)
        assert h.has_entity("@e[tag=t141_dead]"), "Resurrected sheep missing on server after commit"
        c4 = _parse_res(h.rreturn("scrub continuity"))
        dt = int(c4.get("client_ticks", 0)) - int(c0.get("client_ticks", 0))
        assert dt >= 4, f"Expected >=4 client ticks after commit, got dt={dt}: c0={c0}, c4={c4}"
        c4_cows = [m for m in c4.get("mobs", []) if m.get("kind") == "minecraft:cow" and _in_pen(m)]
        c4_sheep = [m for m in c4.get("mobs", []) if m.get("kind") == "minecraft:sheep" and _in_pen(m)]
        assert len(c4_cows) == 1 and len(c4_sheep) == 1, f"Pen mobs lost after AddEntity: {c4}"
        assert c4_cows[0].get("age") == cow_prev.get("age", 0) + dt, (
            f"Surviving cow age reset after +{dt} ticks: prev={cow_prev}, after={c4_cows[0]}"
        )
        assert c4_sheep[0].get("age") == sheep_prev.get("age", 0) + dt, (
            f"Resurrected sheep age reset by AddEntity after +{dt} ticks: prev={sheep_prev}, after={c4_sheep[0]}"
        )
        assert float(c4_sheep[0].get("limb_pos", 0.0)) + 1e-4 >= float(sheep_prev.get("limb_pos", 0.0)), (
            f"Resurrected sheep limb_pos reset backwards by AddEntity: prev={sheep_prev}, after={c4_sheep[0]}"
        )
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("kill @e[type=!player]")
        h.command("fill 16 64 16 26 69 26 minecraft:air")
        h.tp(0.5, 65.0, 0.5)
        h.rreturn("scrub off")
        h.wait(2)


def test_142_scrub_seamless_particle_position_velocity_and_age_continuity(h):
    _setup_scrub(h)
    try:
        # Sky platform avoids low-altitude ambient leaf/water particles.
        h.command("fill -3 159 -3 3 159 3 minecraft:stone")
        h.command("fill -3 160 -3 3 164 3 minecraft:air")
        h.tp(0.5, 160.0, 0.5)
        h.wait(24)

        origin = [0.5, 162.5, 2.5]
        h.command("particle minecraft:flame 0.5 162.5 2.5 0.0 0.0 0.0 0.08 16")
        h.wait(3)
        t_mid = int(_parse_res(h.rreturn("scrub continuity")).get("game_time", 0))
        h.wait(6)

        h.rreturn("scrub start")
        anchor = int(_parse_res(h.rreturn("scrub status")).get("anchor_tick", 0))
        h.rreturn(f"scrub seek_ticks {t_mid - anchor}")
        prev = _parse_res(h.rreturn("scrub continuity"))
        prev_parts = [p for p in prev.get("particles", []) if p.get("ty") == "Flame"]
        assert len(prev_parts) == 16, f"Expected 16 Flame particles in preview: {prev}"

        def _dist(a, b):
            return ((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2) ** 0.5

        prev_mean_dist = sum(_dist(p["pos"], origin) for p in prev_parts) / len(prev_parts)
        assert prev_mean_dist > 0.02, f"Preview flame particles did not drift: {prev_parts[:3]}"
        min_prev_age = min(p.get("age", 0) for p in prev_parts)
        assert min_prev_age >= 2, f"Preview flame ages too low: {prev_parts[:3]}"

        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), f"Commit failed: {res_c}"

        c0 = _parse_res(h.rreturn("scrub continuity_commit"))
        c0_parts = [p for p in c0.get("particles", []) if p.get("ty") == "Flame"]
        assert len(c0_parts) == len(prev_parts), (
            f"Flame count changed at commit T+0: prev={len(prev_parts)}, c0={len(c0_parts)}"
        )
        assert all(
            _dist(a["pos"], b["pos"]) < 1e-6 and _dist(a["vel"], b["vel"]) < 1e-6 and a["age"] == b["age"]
            for a, b in zip(prev_parts, c0_parts)
        ), f"Particles snapped or lost velocity at commit T+0: prev={prev_parts[:2]}, c0={c0_parts[:2]}"

        h.wait(2)
        c2 = _parse_res(h.rreturn("scrub continuity"))
        dt = int(c2.get("game_time", 0)) - int(prev.get("game_time", 0))
        c2_parts = [p for p in c2.get("particles", []) if p.get("ty") == "Flame"]
        assert len(c2_parts) >= 4, f"Flame particles vanished after +{dt} ticks: {c2}"
        c2_mean_dist = sum(_dist(p["pos"], origin) for p in c2_parts) / len(c2_parts)
        assert c2_mean_dist > prev_mean_dist * 0.85, (
            f"Particles snapped back toward birth origin after commit: prev_d={prev_mean_dist:.3f}, c2_d={c2_mean_dist:.3f}"
        )
        assert min(p.get("age", 0) for p in c2_parts) >= min_prev_age + dt, (
            f"Flame ages did not increment by +{dt}: prev_min={min_prev_age}, c2={c2_parts[:2]}"
        )
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("fill -3 159 -3 3 159 3 minecraft:air")
        h.tp(0.5, 65.0, 0.5)
        h.rreturn("scrub off")
        h.wait(2)


def test_143_scrub_preview_hand_and_mining_freeze_no_jitter(h):
    _setup_scrub(h)
    try:
        h.command("gamemode survival @s")
        h.command("clear @s")
        h.command("fill -2 64 -2 4 64 6 minecraft:stone")
        h.command("fill -2 65 -2 4 69 6 minecraft:air")
        h.command("setblock 0 65 3 minecraft:oak_log")
        h.tp(0.5, 65.0, 0.5)
        h.raw_send("look 0 22")
        for _ in range(30):
            st_pre = h.state()
            blk = (st_pre.get("looking_at") or {}).get("block") or {}
            if (
                st_pre.get("gamemode") == "survival"
                and blk.get("pos") == [0, 65, 3]
                and "oak_log" in str(blk.get("block", ""))
            ):
                break
            h.wait(1)
        st_chk = h.state()
        assert "oak_log" in str(((st_chk.get("looking_at") or {}).get("block") or {}).get("block", "")), (
            f"Player not aiming at oak_log before mining: {st_chk}"
        )

        h.raw_send("mouse left down")
        started_mine = False
        for _ in range(20):
            cont_now = _parse_res(h.rreturn("scrub continuity"))
            hand_now = cont_now.get("hand", {})
            if hand_now.get("mining") and hand_now.get("swinging"):
                started_mine = True
                break
            h.wait(1)
        assert started_mine, (
            f"Mining/swinging continuity did not start on LMB hold: {_parse_res(h.rreturn('scrub continuity'))}"
        )
        h.wait(2)
        cont_mid = _parse_res(h.rreturn("scrub continuity"))
        assert cont_mid.get("hand", {}).get("mining") and cont_mid.get("hand", {}).get("swinging"), (
            f"Mining/swinging continuity did not stay active: {cont_mid}"
        )
        mine_tick = int(cont_mid.get("game_time", 0))
        for _ in range(15):
            if _server_tick(h) >= mine_tick + 2:
                break
            h.wait(1)
        h.rreturn("scrub start")
        # Stop at a fractional tick mid-break inside active mining so sub-tick hand continuity runs.
        info = h.rreturn("scrub seek_ticks 0")
        m_cur = re.search(r"to tick\s+(-?\d+(?:\.\d+)?)\s+\(", str(info))
        assert m_cur is not None, f"Unexpected scrub seek output: {info}"
        delta = round(float(mine_tick) - float(m_cur.group(1))) - 0.35
        h.rreturn(f"scrub seek_ticks {delta:.2f}")

        p0 = _parse_res(h.rreturn("scrub continuity")).get("hand", {})
        assert p0.get("swinging", False), f"Expected mid-swing in sub-tick preview: {p0}"
        assert p0.get("mining", False), f"Expected active mining in sub-tick preview: {p0}"
        assert abs(float(p0.get("swing_anim", 0.0)) - float(p0.get("swing_old_anim", -1.0))) < 1e-6, (
            f"Sub-tick preview left swing_anim != swing_old_anim (camera_fraction jitter): {p0}"
        )
        assert abs(float(p0.get("height_main", 0.0)) - float(p0.get("height_old_main", -1.0))) < 1e-6, (
            f"Sub-tick preview left height_main != height_old_main (camera_fraction jitter): {p0}"
        )
        assert abs(float(p0.get("sway_x", 0.0)) - float(p0.get("sway_x_o", 999.0))) < 1e-6, (
            f"Sub-tick preview left sway_x != sway_x_o: {p0}"
        )
        assert abs(float(p0.get("sway_y", 0.0)) - float(p0.get("sway_y_o", 999.0))) < 1e-6, (
            f"Sub-tick preview left sway_y != sway_y_o: {p0}"
        )

        # Hold LMB across multiple 20 Hz client tick windows: hand and mining must stay frozen.
        for idx in range(5):
            time.sleep(0.11)
            pi = _parse_res(h.rreturn("scrub continuity")).get("hand", {})
            assert pi == p0, (
                f"Hand/mining state drifted or ticked during scrub hold step {idx}: expected {p0}, got {pi}"
            )

        h.raw_send("mouse left up")
        time.sleep(0.25)
        p_rel = _parse_res(h.rreturn("scrub continuity")).get("hand", {})
        assert p_rel == p0, f"Hand/mining changed on mouse release during scrub: expected {p0}, got {p_rel}"

        # Commit on a whole tick with LMB held and verify block finishes breaking seamlessly.
        h.rreturn("scrub seek_ticks 0.35")
        h.raw_send("mouse left down")
        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), f"Commit failed: {res_c}"

        broke = False
        for _ in range(60):
            h.wait(2)
            if "test passed" in str(h.command("execute if block 0 65 3 minecraft:air")).lower():
                broke = True
                break
        assert broke, "Oak log failed to finish breaking after scrub hold + commit"
    finally:
        try:
            h.raw_send("mouse left up")
        except Exception:
            pass
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("gamemode creative @s")
        h.command("fill 0 65 3 0 65 3 minecraft:air")
        h.rreturn("scrub off")
        h.wait(2)


def test_144_scrub_playback_speed_and_spline_interpolation(h):
    """Verify dt-independent reverse/forward playback, J/K/L/Space/HUD controls, and overshoot-free spline interpolation."""
    _setup_scrub(h)
    try:
        h.command("gamemode creative @s")
        h.command("fill -4 64 -4 12 64 12 minecraft:stone")
        h.command("fill -4 65 -4 12 72 12 minecraft:air")
        h.command("tp @s 0.5 65.0 0.5 170 0")
        h.wait(6)

        # Record a smooth arc crossing the +/-180 deg yaw boundary and a vertical hop.
        arc_points = [
            (1.0, 65.0, 0.5, 174.0, 2.0),
            (1.6, 65.8, 0.7, 178.0, 4.0),
            (2.3, 66.4, 1.0, -178.0, 6.0),
            (3.1, 66.8, 1.4, -174.0, 4.0),
            (4.0, 66.4, 1.9, -170.0, 2.0),
            (5.0, 65.8, 2.5, -166.0, 0.0),
            (6.0, 65.0, 3.2, -162.0, -2.0),
        ]
        for x, y, z, yaw, pitch in arc_points:
            h.command(f"tp @s {x} {y} {z} {yaw} {pitch}")
            h.wait(4)
        h.wait(10)

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), f"Scrub did not start: {res_s}"
        st0 = _parse_res(h.rreturn("scrub status"))
        assert abs(float(st0.get("playback_speed", 99.0))) < 1e-3, f"Expected paused on scrub start: {st0}"
        t_anchor = float(st0["current_time"])

        # HUD must expose transport buttons (reverse, play/pause, forward).
        h.wait(2)
        bounds = h.rreturn("ui scrub_hud")
        assert isinstance(bounds, dict), f"Expected dict from ui scrub_hud: {bounds}"
        for key in ("rev_center", "play_center", "fwd_center"):
            assert key in bounds and bounds[key][0] > 0 and bounds[key][1] > 0, (
                f"Missing transport button {key} in scrub_hud: {bounds}"
            )

        # Start reverse playback (-1.0x) and verify continuous dt-driven rewind.
        h.rreturn("scrub play -1.0")
        st_play = _parse_res(h.rreturn("scrub status"))
        assert abs(float(st_play.get("playback_speed", 0.0)) - (-1.0)) < 0.05, st_play
        h.wait(8)
        st_rev1 = _parse_res(h.rreturn("scrub status"))
        t_rev1 = float(st_rev1["current_time"])
        assert t_rev1 < t_anchor - 2.0, f"Reverse playback did not rewind smoothly: anchor={t_anchor}, now={t_rev1}"

        # Pause stops movement cleanly.
        h.rreturn("scrub pause")
        st_p0 = _parse_res(h.rreturn("scrub status"))
        assert abs(float(st_p0.get("playback_speed", 99.0))) < 1e-3, st_p0
        t_paused = float(st_p0["current_time"])
        h.wait(5)
        st_p1 = _parse_res(h.rreturn("scrub status"))
        assert abs(float(st_p1["current_time"]) - t_paused) < 0.05, (
            f"Time drifted while paused: {t_paused} -> {st_p1['current_time']}"
        )

        # Forward playback (+2.0x) advances time back toward anchor.
        h.rreturn("scrub play 2.0")
        h.wait(6)
        st_fwd = _parse_res(h.rreturn("scrub status"))
        t_fwd = float(st_fwd["current_time"])
        assert t_fwd > t_paused + 2.0, f"Forward playback did not advance: paused={t_paused}, now={t_fwd}"
        h.rreturn("scrub pause")

        # Sub-tick spline check across the +/-180 deg yaw wrap: no wrap flip to ~0 deg and smooth mid-position.
        h.rreturn("scrub step 9999.0")
        h.rreturn("scrub step -26.5")
        st_mid = _parse_res(h.rreturn("scrub status"))
        p_mid = h.state().get("player", {})
        assert "yaw" in p_mid and "position" in p_mid, f"Missing player pose in state(): {p_mid}"
        yaw_mid = float(p_mid["yaw"])
        pos_mid = p_mid["position"]
        assert abs(yaw_mid) > 140.0, (
            f"Spline yaw wrap glitch across +/-180 deg: got yaw={yaw_mid} at {st_mid}"
        )
        assert 0.4 <= pos_mid[0] <= 6.2 and 64.9 <= pos_mid[1] <= 67.0, (
            f"Spline position out of monotone bounds: pos={pos_mid}"
        )

        # J / K / L hotkeys control speed directly while scrubbing.
        h.raw_send("key j tap")
        h.wait(1)
        assert abs(float(_parse_res(h.rreturn("scrub status")).get("playback_speed", 0.0)) - (-1.0)) < 0.05
        h.raw_send("key j tap")
        h.wait(1)
        assert abs(float(_parse_res(h.rreturn("scrub status")).get("playback_speed", 0.0)) - (-2.0)) < 0.05
        h.raw_send("key k tap")
        h.wait(1)
        assert abs(float(_parse_res(h.rreturn("scrub status")).get("playback_speed", 99.0))) < 0.05
        h.raw_send("key l tap")
        h.wait(1)
        assert abs(float(_parse_res(h.rreturn("scrub status")).get("playback_speed", 0.0)) - 1.0) < 0.05

        h.rreturn("scrub cancel")
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.wait(2)











def test_145_scrub_render_clocks_and_section_light(h):
    """Verify scrub rewinds client render clocks (world.game_time, texture_ticks, day_time) and chunk section light cleanly."""
    _setup_scrub(h)
    try:
        h.command("gamemode creative @s")
        # Build a sealed stone room around (10, 66, 10) with zero sky/block light.
        h.command("fill 6 64 6 14 70 14 minecraft:stone")
        h.command("fill 7 65 7 13 69 13 minecraft:air")
        h.command("time set 1000")
        h.command("tp @s 10.5 65.0 12.5 180 0")
        h.wait(12)

        def _block_light(x, y, z):
            res = h.raw_send(f"light {x} {y} {z} {x} {y} {z}")
            blk = res.get("block", "")
            assert len(blk) == 1 and blk != ".", f"Invalid light response at {(x, y, z)}: {res}"
            return int(blk, 16)

        light_dark = _block_light(10, 66, 10)
        assert light_dark == 0, f"Expected dark room before torch, got block_light={light_dark}"
        st_dark = _parse_res(h.rreturn("scrub status"))
        dark_tick = int(st_dark.get("render_game_time") or _server_tick(h))

        # Place torch and jump day_time forward.
        h.command("setblock 10 65 10 minecraft:torch")
        h.command("time set 13000")
        for _ in range(15):
            if _block_light(10, 66, 10) >= 12 and _server_tick(h) >= dark_tick + 18:
                break
            h.wait(2)
        light_lit = _block_light(10, 66, 10)
        assert light_lit >= 12, f"Expected bright room after torch, got block_light={light_lit}"

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), f"Scrub did not start: {res_s}"
        st_anchor = _parse_res(h.rreturn("scrub status"))
        anchor_gt = int(st_anchor["render_game_time"])
        anchor_tex = int(st_anchor["texture_ticks"])

        # Rewind back before torch & time jump.
        _scrub_seek_to_tick(h, dark_tick)
        st_prev = _parse_res(h.rreturn("scrub status"))
        prev_gt = int(st_prev["render_game_time"])
        prev_tex = int(st_prev["texture_ticks"])
        prev_day = int(st_prev["day_time"])
        assert prev_gt < anchor_gt - 15, f"render_game_time did not rewind: anchor={anchor_gt}, prev={prev_gt}"
        assert prev_tex < anchor_tex - 15, f"texture_ticks did not rewind: anchor={anchor_tex}, prev={prev_tex}"
        assert (prev_day % 24000) < 6000, f"day_time did not rewind in preview: {prev_day} (tod={prev_day % 24000})"

        light_prev = _block_light(10, 66, 10)
        assert light_prev == 0, f"Future torch light leaked into rewound preview: block_light={light_prev}"

        # Cancel must restore live clocks and torch light.
        h.rreturn("scrub cancel")
        h.wait(2)
        assert _block_light(10, 66, 10) >= 12, "Torch light not restored after scrub cancel"

        # Commit at dark moment removes torch and light cleanly.
        h.rreturn("scrub start")
        _scrub_seek_to_tick(h, dark_tick)
        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), f"Scrub commit failed: {res_c}"
        h.wait(1)
        assert _block_light(10, 66, 10) == 0, f"Light remained after dark scrub commit: {_block_light(10, 66, 10)}"
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("fill 6 64 6 14 70 14 minecraft:air")
        h.rreturn("scrub off")
        h.wait(2)


def test_146_scrub_visual_fx_eye_height_effects_and_titles(h):
    """Verify scrub records and smoothly rewinds eye_height (crouch), client potion effects, screen_fx (nausea), and titles."""
    _setup_scrub(h)
    try:
        h.command("gamemode survival @s")
        h.command("effect clear @s")
        h.command("title @s clear")
        h.command("fill -2 64 -2 2 64 2 minecraft:stone")
        h.command("fill -2 65 -2 2 69 2 minecraft:air")
        h.command("tp @s 0.5 65.0 0.5 0 0")
        h.wait(10)

        st_stand = _parse_res(h.rreturn("scrub status"))
        assert float(st_stand["eye_height"]) > 1.55, f"Expected standing eye_height ~1.62: {st_stand}"

        # Phase 1: Crouch + Nausea + Night Vision + Title.
        h.raw_send("key shift down")
        h.command("effect give @s minecraft:nausea 20 0 true")
        h.command("effect give @s minecraft:night_vision 20 0 true")
        h.command('title @s title "ScrubFX"')
        h.wait(16)
        st_fx = _parse_res(h.rreturn("scrub status"))
        t_phase1 = int(st_fx["render_game_time"])
        assert float(st_fx["eye_height"]) < 1.40, f"Expected crouched eye_height < 1.40: {st_fx}"
        assert int(st_fx["effects_count"]) >= 2, f"Expected >=2 client effects: {st_fx}"
        assert float(st_fx["nausea_fx"]) > 0.05, f"Expected nausea_fx > 0.05: {st_fx}"
        assert st_fx["has_title"] is True, f"Expected active title: {st_fx}"

        # Phase 2: Stand up, clear effects and titles, let nausea fade out.
        h.raw_send("key shift up")
        h.command("effect clear @s")
        h.command("title @s clear")
        h.wait(22)
        st_clear = _parse_res(h.rreturn("scrub status"))
        assert float(st_clear["eye_height"]) > 1.55, f"Expected standing eye_height after uncrouch: {st_clear}"
        assert int(st_clear["effects_count"]) == 0, f"Expected 0 effects after clear: {st_clear}"
        assert float(st_clear["nausea_fx"]) < 0.01, f"Expected nausea_fx faded out: {st_clear}"
        assert st_clear["has_title"] is False, f"Expected cleared title: {st_clear}"

        # Rewind preview back into exact peak tick of Phase 1.
        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s
        anchor1 = int(_parse_res(h.rreturn("scrub status"))["anchor_tick"])
        h.rreturn(f"scrub seek_ticks {t_phase1 - anchor1}")
        st_prev = _parse_res(h.rreturn("scrub status"))
        assert float(st_prev["eye_height"]) < 1.40, f"eye_height did not rewind to crouch in preview: {st_prev}"
        assert int(st_prev["effects_count"]) >= 2, f"Client potion effects did not rewind in preview: {st_prev}"
        assert float(st_prev["nausea_fx"]) > 0.05, f"screen_fx.nausea did not rewind in preview: {st_prev}"
        assert st_prev["has_title"] is True, f"Title did not rewind in preview: {st_prev}"

        # Cancel restores live clear state.
        h.rreturn("scrub cancel")
        h.wait(2)
        st_post_cancel = _parse_res(h.rreturn("scrub status"))
        assert float(st_post_cancel["eye_height"]) > 1.55, st_post_cancel
        assert int(st_post_cancel["effects_count"]) == 0, st_post_cancel
        assert float(st_post_cancel["nausea_fx"]) < 0.01, st_post_cancel
        assert st_post_cancel["has_title"] is False, st_post_cancel

        # Commit at exact Phase 1 peak tick preserves title, nausea FX & effects instead of wiping them on commit.
        h.rreturn("scrub start")
        anchor2 = int(_parse_res(h.rreturn("scrub status"))["anchor_tick"])
        h.rreturn(f"scrub seek_ticks {t_phase1 - anchor2}")
        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), res_c
        st_commit = _parse_res(h.rreturn("scrub status"))
        assert st_commit["has_title"] is True, f"Title wiped on scrub commit: {st_commit}"
        assert float(st_commit["nausea_fx"]) > 0.05, f"Nausea FX wiped on scrub commit: {st_commit}"
        assert int(st_commit["effects_count"]) >= 2, f"Effects wiped on scrub commit: {st_commit}"
    finally:
        try:
            h.raw_send("key shift up")
        except Exception:
            pass
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("effect clear @s")
        h.command("title @s clear")
        h.command("gamemode creative @s")
        h.rreturn("scrub off")
        h.wait(2)


def test_147_scrub_streaming_audio_tape(h):
    """Verify streaming tape-scrub audio captures volume/pitch, streams reverse & forward PCM, and silences immediately on pause."""
    _setup_scrub(h)
    try:
        h.command("fill -2 64 -2 2 64 2 minecraft:stone")
        h.command("fill -2 65 -2 2 69 2 minecraft:air")
        h.command("tp @s 0.5 65.0 0.5 0 0")
        h.wait(6)

        # Trigger a loud, sustained positional sound with explicit non-default volume & pitch.
        h.command("stopsound @s")
        h.command("execute at @s run playsound minecraft:block.bell.use master @s ~ ~ ~ 0.8 1.4")
        st_rec = {}
        for _ in range(10):
            h.wait(2)
            st_rec = _parse_res(h.rreturn("scrub status"))
            if int(st_rec.get("sounds", 0)) >= 1 and float(st_rec.get("last_sound_pitch", 0.0)) > 1.2:
                break
        assert int(st_rec["sounds"]) >= 1, f"Expected captured sounds >= 1: {st_rec}"
        assert float(st_rec["last_sound_pitch"]) > 1.2, (
            f"Expected captured sound pitch > 1.2 (real pitch, not hardcoded 1.0): {st_rec}"
        )
        assert float(st_rec["last_sound_vol"]) > 0.2, f"Expected positive captured volume: {st_rec}"
        # Wait remaining ticks so the OGG finishes decoding on the worker thread while inside bell decay.
        h.wait(16)

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s

        # Continuous reverse playback through the bell tail must stream non-zero PCM samples.
        h.rreturn("scrub play -1.0")
        h.wait(6)
        st_rev = _parse_res(h.rreturn("scrub status"))
        assert int(st_rev["audio_tape_frames"]) >= 2, f"Expected reverse tape audio frames >= 2: {st_rev}"
        assert int(st_rev["audio_tape_voices"]) >= 1, f"Expected active tape voice during reverse play: {st_rev}"
        assert float(st_rev["audio_tape_rms"]) > 0.0005, f"Expected non-zero tape RMS during reverse play: {st_rev}"
        assert int(st_rev["audio_tape_dir"]) == -1, f"Expected audio_tape_dir == -1 during reverse play: {st_rev}"

        # Pausing must immediately drop active voices and RMS to 0 (after fade-out tail).
        h.rreturn("scrub pause")
        h.wait(3)
        st_pause = _parse_res(h.rreturn("scrub status"))
        assert int(st_pause["audio_tape_voices"]) == 0, f"Tape voices did not silence on pause: {st_pause}"
        assert float(st_pause["audio_tape_rms"]) == 0.0, f"Tape RMS did not drop to 0 on pause: {st_pause}"
        assert int(st_pause["audio_tape_dir"]) == 0, f"Tape direction not 0 on pause: {st_pause}"

        # Playing forward through the same sound must stream forward PCM samples.
        h.rreturn("scrub play 1.0")
        h.wait(5)
        st_fwd = _parse_res(h.rreturn("scrub status"))
        assert int(st_fwd["audio_tape_frames"]) > int(st_rev["audio_tape_frames"]), (
            f"Expected additional tape frames during forward play: rev={st_rev}, fwd={st_fwd}"
        )
        assert int(st_fwd["audio_tape_voices"]) >= 1, f"Expected active tape voice during forward play: {st_fwd}"
        assert float(st_fwd["audio_tape_rms"]) > 0.0005, f"Expected non-zero tape RMS during forward play: {st_fwd}"
        assert int(st_fwd["audio_tape_dir"]) == 1, f"Expected audio_tape_dir == 1 during forward play: {st_fwd}"

        h.rreturn("scrub cancel")
        h.wait(2)
        st_done = _parse_res(h.rreturn("scrub status"))
        assert int(st_done["audio_tape_voices"]) == 0, f"Tape voices remained after cancel: {st_done}"
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.wait(2)


def test_148_scrub_seamless_commit_prematerialize_and_speed_fov(h):
    """Verify background server.post pre-materialization cache hits on commit and legitimate Speed FOV is preserved."""
    _setup_scrub(h)
    try:
        h.command("gamemode survival @s")
        h.command("effect clear @s")
        h.command("fill -2 64 -2 2 64 2 minecraft:stone")
        h.command("fill -2 65 -2 2 69 2 minecraft:air")
        h.command("tp @s 0.5 65.0 0.5 0 0")
        h.wait(6)

        # Phase 1: Speed III active (non-sprinting, legitimate elevated FOV).
        h.command("effect give @s minecraft:speed 30 2 true")
        p_speed = {}
        for _ in range(15):
            p_speed = h.state().get("player", {})
            if float(p_speed.get("fov_modifier", 1.0)) > 1.15:
                break
            h.wait(2)
        assert not p_speed.get("sprinting", False), f"Expected non-sprinting Speed III state: {p_speed}"
        assert float(p_speed.get("fov_modifier", 1.0)) > 1.15, (
            f"Expected Speed III fov_modifier > 1.15 before scrub: {p_speed}"
        )
        phase1_tick = _server_tick(h)

        # Phase 2: Modify a block and clear speed.
        h.command("setblock 2 65 0 minecraft:gold_block")
        h.command("effect clear @s")
        for _ in range(15):
            blk_now = str(h.block(2, 65, 0)).lower()
            fov_now = float(h.state().get("player", {}).get("fov_modifier", 1.0))
            if "gold_block" in blk_now and fov_now < 1.05:
                break
            h.wait(2)

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s
        _scrub_seek_to_tick(h, phase1_tick)
        # Pause briefly so non-blocking server.post pre-materializes the settled target tick.
        h.wait(5)
        st_prev = _parse_res(h.rreturn("scrub status"))
        target_tick = int(round(float(st_prev["current_time"])))
        hits_before = int(st_prev["premat_cache_hits"])
        assert int(st_prev["premat_cached_tick"]) == target_tick, (
            f"Background pre-materialization did not warm target tick {target_tick}: {st_prev}"
        )

        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), res_c

        st_after = _parse_res(h.rreturn("scrub status"))
        assert int(st_after["premat_cache_hits"]) >= hits_before + 1, (
            f"Commit did not hit pre-materialized cache: before={hits_before}, after={st_after}"
        )

        p_after = h.state().get("player", {})
        assert not p_after.get("sprinting", False), f"Unexpected sprinting after commit: {p_after}"
        assert float(p_after.get("fov_modifier", 1.0)) > 1.12, (
            f"Legitimate Speed III FOV was slammed to 1.0 on scrub commit: {p_after}"
        )
        assert "air" in str(h.block(2, 65, 0)).lower(), f"Block did not roll back: {h.block(2, 65, 0)}"
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("effect clear @s")
        h.command("setblock 2 65 0 minecraft:air")
        h.command("gamemode creative @s")
        h.rreturn("scrub off")
        h.wait(2)


def test_149_scrub_preview_cache_pool_gc_and_item_merge(h):
    """Verify paused zero-work preview frame cache, item stack merge count rewind, entity pool GC, and O(N) particles."""
    _setup_scrub(h)
    try:
        h.command("fill -4 64 -4 8 64 4 minecraft:stone")
        h.command("fill -4 65 -4 8 70 4 minecraft:air")
        h.command("tp @s 0.5 65.0 0.5 -90 10")
        h.wait(2)
        h.command("kill @e[type=minecraft:item]")
        h.command("kill @e[tag=t149_tmp]")
        h.wait(4)

        # Phase 1: Single dropped diamond stack (count=17; finite PickupDelay so vanilla allows merging).
        h.command(
            'summon minecraft:item 3.5 65.2 0.5 {Item:{id:"minecraft:diamond",count:17},PickupDelay:400}'
        )
        h.wait(12)
        st_p1 = _parse_res(h.rreturn("scrub status"))
        t_phase1 = int(st_p1["render_game_time"])
        assert int(st_p1["dropped_max_count"]) == 17, f"Expected single dropped item count=17: {st_p1}"
        pool_mobs_p1 = int(st_p1["pool_mobs"])
        pool_ents_p1 = int(st_p1["pool_ents"])

        # Phase 2: Merge second diamond stack (count 17 -> 34), spawn temporary mobs & boats, plus dense particle burst.
        h.command(
            'summon minecraft:item 3.5 65.2 0.5 {Item:{id:"minecraft:diamond",count:17},PickupDelay:400}'
        )
        for i in range(4):
            h.command(f'summon minecraft:zombie {4.5 + i} 65.0 2.5 {{NoAI:1b,Tags:["t149_tmp"]}}')
        for i in range(3):
            h.command(f'summon minecraft:oak_boat {4.5 + i} 65.0 -2.5 {{Tags:["t149_tmp"]}}')
        h.command("particle minecraft:flame 3.5 66.0 0.5 1.0 1.0 1.0 0.05 300 force @s")
        h.wait(28)

        st_p2 = _parse_res(h.rreturn("scrub status"))
        assert int(st_p2["dropped_max_count"]) == 34, f"Expected merged dropped item count=34: {st_p2}"
        assert int(st_p2["pool_mobs"]) >= pool_mobs_p1 + 4, f"Pool did not track new mobs: p1={pool_mobs_p1}, p2={st_p2}"
        assert int(st_p2["pool_ents"]) >= pool_ents_p1 + 3, f"Pool did not track new boats: p1={pool_ents_p1}, p2={st_p2}"

        # Enter scrub, rewind to exact Phase 1 tick (strictly before merge, zombies, and boats), and pause.
        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s
        anchor = int(_parse_res(h.rreturn("scrub status"))["anchor_tick"])
        h.rreturn(f"scrub seek_ticks {t_phase1 - anchor}")
        h.wait(6)

        st_prev = _parse_res(h.rreturn("scrub status"))
        assert int(st_prev["dropped_max_count"]) == 17, (
            f"Dropped item stack count did not rewind across merge in preview: {st_prev}"
        )
        assert int(st_prev["preview_cache_hits"]) >= 2, (
            f"Zero-work paused preview frame cache did not hit while stationary: {st_prev}"
        )

        # Exercise sub-tick O(N) particle matching over the particle burst, then return to Phase 1 and commit.
        h.rreturn("scrub seek_ticks 14.5")
        h.wait(2)
        h.rreturn("scrub seek_ticks -14.5")
        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), res_c

        st_after = _parse_res(h.rreturn("scrub status"))
        assert int(st_after["pool_mobs"]) <= int(st_p2["pool_mobs"]) - 3, (
            f"Pool GC did not free discarded future mob templates: p2={st_p2}, after={st_after}"
        )
        assert int(st_after["pool_ents"]) <= int(st_p2["pool_ents"]) - 3, (
            f"Pool GC did not free discarded future non-mob entities: p2={st_p2}, after={st_after}"
        )
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("kill @e[type=minecraft:item]")
        h.command("kill @e[tag=t149_tmp]")
        h.rreturn("scrub off")
        h.wait(2)


def test_151_scrub_freezes_player_water_current_and_gravity(h):
    """During scrub preview (including pause cache and reverse play/pause), player physics (water current & gravity) must stay frozen."""
    _setup_scrub(h)
    try:
        h.command("gamemode creative @s")
        h.command("fill -2 64 -2 2 64 16 minecraft:stone")
        h.command("fill -1 65 -1 1 68 15 minecraft:air")
        h.command("fill -2 65 -2 -2 68 16 minecraft:stone")
        h.command("fill 2 65 -2 2 68 16 minecraft:stone")
        h.command("fill -1 65 -2 1 68 -2 minecraft:stone")
        h.command("fill -1 65 16 1 68 16 minecraft:stone")
        h.command("setblock 0 65 0 minecraft:water")
        for _ in range(30):
            if "water" in str(h.block(0, 65, 4).get("block", "")).lower():
                break
            h.wait(2)
        assert "water" in str(h.block(0, 65, 4).get("block", "")).lower(), "Water channel did not flow to z=4"

        # Verify water current carries survival player before scrub.
        h.command("gamemode survival @s")
        h.tp(0.5, 65.0, 2.0)
        h.wait(12)
        pos_flow = h.state().get("player", {}).get("position", [0, 0, 0])
        assert pos_flow[2] > 2.3, f"Water current did not push player before scrub (invalid baseline): {pos_flow}"

        # Reset into active current, play a few ticks, enter scrub and pause.
        h.tp(0.5, 65.0, 2.0)
        h.wait(8)
        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s
        h.rreturn("scrub play -1.0")
        h.wait(4)
        h.rreturn("scrub pause")
        h.wait(2)

        st_paused = h.state()
        t_paused = int(st_paused.get("ticks", 0))
        pos_paused = list(st_paused.get("player", {}).get("position", [0, 0, 0]))
        assert 0.0 < pos_paused[0] < 1.0 and pos_paused[2] >= 1.5, f"Unexpected paused position in water: {pos_paused}"

        # Hold stationary paused preview for >1s while water surrounds the player.
        h.wait(25)
        st_after = h.state()
        t_after = int(st_after.get("ticks", 0))
        pos_after = list(st_after.get("player", {}).get("position", [0, 0, 0]))
        assert t_after >= t_paused + 20, f"Client ticks did not advance during scrub wait: {t_paused} -> {t_after}"
        drift = max(abs(pos_after[i] - pos_paused[i]) for i in range(3))
        assert drift < 1e-4, (
            f"Player physics leaked during paused scrub in water current! paused={pos_paused}, after={pos_after}, drift={drift:.6f}"
        )

        # Cancel scrub and confirm normal water physics resumes.
        res_x = h.rreturn("scrub cancel")
        assert "cancel" in str(res_x).lower(), res_x
        h.tp(0.5, 65.0, 2.0)
        h.wait(12)
        pos_resumed = h.state().get("player", {}).get("position", [0, 0, 0])
        assert pos_resumed[2] > 2.3, f"Water current did not resume after scrub cancel: {pos_resumed}"

        # Part B: Mid-air freefall must also stay frozen during scrub pause.
        h.tp(0.5, 92.0, 2.0)
        h.wait(4)
        res_s2 = h.rreturn("scrub start")
        assert "started" in str(res_s2).lower(), res_s2
        h.rreturn("scrub pause")
        h.wait(2)
        pos_air0 = list(h.state().get("player", {}).get("position", [0, 0, 0]))
        assert pos_air0[1] > 75.0, f"Player already hit ground before air scrub check: {pos_air0}"
        h.wait(22)
        pos_air1 = list(h.state().get("player", {}).get("position", [0, 0, 0]))
        air_drift = max(abs(pos_air1[i] - pos_air0[i]) for i in range(3))
        assert air_drift < 1e-4, (
            f"Gravity leaked during paused mid-air scrub! before={pos_air0}, after={pos_air1}, drift={air_drift:.6f}"
        )
        h.rreturn("scrub cancel")
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("gamemode creative @s")
        h.tp(0.5, 65.0, 0.5)
        h.command("fill -2 64 -2 2 68 16 minecraft:air")
        h.command("fill -2 64 -2 2 64 16 minecraft:grass_block")
        h.rreturn("scrub off")
        h.wait(2)


def test_152_scrub_ram_to_disk_spill_and_hud_tint(h):
    """Default 4GB limit, RAM-to-disk spillover at 30s, HUD teal tint separation, and lossless disk scrub."""
    _setup_scrub(h)
    try:
        st_def = _parse_res(h.rreturn("scrub status"))
        assert st_def.get("scrub_disk_limit_mb") == 4096, f"Expected 4096 MB default: {st_def}"
        assert st_def.get("disk_limit_bytes") == 4096 * 1024 * 1024, (
            f"Expected 4 GiB limit bytes: {st_def}"
        )

        h.rreturn("scrub clear")
        h.rreturn("scrub history_seconds 30")
        h.command("gamemode creative @s")
        h.tp(0.5, 65.0, 0.5)
        h.wait(6)

        h.command("setblock 0 65 2 minecraft:diamond_block")
        h.wait(10)
        t_before_break = _server_tick(h)
        assert "diamond_block" in h.block(0, 65, 2).get("block", ""), "Diamond block not placed"

        h.wait(12)
        h.command("setblock 0 65 2 minecraft:air")
        h.wait(6)
        assert "air" in h.block(0, 65, 2).get("block", ""), "Diamond block not cleared"
        t_after_break = _server_tick(h)

        # Advance >33s (>600 ticks) so client and server rings spill older segments to disk.
        st_spill = {}
        for i in range(42):
            h.wait(20)
            if i >= 28:
                st_spill = _parse_res(h.rreturn("scrub status"))
                if (
                    st_spill.get("disk_bytes", 0) > 0
                    and st_spill.get("disk_client_segments", 0) >= 1
                    and st_spill.get("disk_server_segments", 0) >= 1
                    and st_spill.get("ram_min_tick", -1) > st_spill.get("disk_min_tick", -1) >= 0
                    and st_spill.get("ram_server_min_tick", -1) > st_spill.get("disk_server_min_tick", -1) >= 0
                    and st_spill.get("disk_min_tick", 10**9) <= t_before_break < st_spill.get("ram_min_tick", -1)
                ):
                    break

        assert st_spill.get("disk_bytes", 0) > 0, f"No scrub bytes spilled to disk: {st_spill}"
        assert st_spill.get("disk_client_segments", 0) >= 1, st_spill
        assert st_spill.get("disk_server_segments", 0) >= 1, st_spill
        assert st_spill.get("ram_min_tick", -1) > st_spill.get("disk_min_tick", -1) >= 0, (
            f"Client history did not tier to disk: {st_spill}"
        )
        assert st_spill.get("ram_server_min_tick", -1) > st_spill.get("disk_server_min_tick", -1) >= 0, (
            f"Server history did not tier to disk: {st_spill}"
        )
        assert st_spill["disk_min_tick"] <= t_before_break < st_spill["ram_min_tick"], (
            f"Target tick {t_before_break} not in disk-only window: {st_spill}"
        )

        # Open HUD and verify disk track rect separation + capture visual screenshot.
        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s
        h.wait(3)
        hud = _parse_res(h.rreturn("ui scrub_hud"))
        disk_rect = hud.get("disk_track_rect", [0, 0, 0, 0])
        ram_rect = hud.get("ram_track_rect", [0, 0, 0, 0])
        assert disk_rect[2] > 2.0, f"HUD disk track segment not visible: {hud}"
        assert ram_rect[2] > 0.0, f"HUD ram track segment invalid: {hud}"
        assert hud.get("ram_min_tick", -1) > hud.get("disk_min_tick", -1) >= 0, hud

        shot_dir = Path(tempfile.gettempdir()) / "rreturn_e2e_screenshots"
        shot_dir.mkdir(parents=True, exist_ok=True)
        h.raw_send(f"screenshot {shot_dir / 'scrub_disk_spill_hud.png'}")
        h.wait(2)

        # Scrub into disk-only tick, then forward across RAM boundary, then back & commit.
        _scrub_seek_to_tick(h, t_before_break)
        h.wait(2)
        assert "diamond_block" in h.block(0, 65, 2).get("block", ""), (
            f"Disk scrub preview failed to restore diamond block at {t_before_break}"
        )

        _scrub_seek_to_tick(h, max(st_spill["ram_min_tick"] + 5, t_after_break + 2))
        h.wait(2)
        assert "air" in h.block(0, 65, 2).get("block", ""), (
            "Forward scrub past RAM boundary failed to hide diamond block"
        )

        _scrub_seek_to_tick(h, t_before_break)
        h.wait(2)
        assert "diamond_block" in h.block(0, 65, 2).get("block", ""), (
            "Backward scrub across RAM->Disk boundary failed to restore diamond block"
        )

        h.rreturn("scrub commit")
        h.wait(4)
        assert "diamond_block" in h.block(0, 65, 2).get("block", ""), (
            "Disk-span scrub commit did not restore diamond block on live server"
        )
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub history_seconds 1200")
        h.command("setblock 0 65 2 minecraft:air")
        h.rreturn("scrub clear")
        h.rreturn("scrub off")
        h.wait(2)


def test_153_scrub_disk_cross_restart_persistence_and_commit(h):
    """Exiting and reopening a world preserves scrub timeline on disk and supports commit across restarts."""
    orig_world = h.world
    test_world = f"rreturn_t153_disk_{int(time.time())}"
    try:
        h.open_world(test_world, seed=54321)
        _setup_scrub(h)
        h.command("gamemode creative @s")
        h.tp(0.5, 65.0, 0.5)
        h.command("fill 2 64 2 6 64 6 minecraft:stone")
        h.command("fill 2 65 2 6 68 6 minecraft:air")
        h.wait(10)

        h.command("setblock 3 65 3 minecraft:emerald_block")
        h.command(
            'setblock 4 65 3 minecraft:chest{Items:[{Slot:0b,id:"minecraft:diamond",Count:5b}]}'
        )
        h.wait(15)
        t_s1_keep = _server_tick(h)
        assert "emerald_block" in h.block(3, 65, 3).get("block", "")
        assert "air" in h.block(5, 65, 3).get("block", "")

        h.command("setblock 3 65 3 minecraft:gold_block")
        h.command(
            'setblock 4 65 3 minecraft:chest{Items:[{Slot:0b,id:"minecraft:diamond",Count:1b}]}'
        )
        h.wait(12)
        assert "gold_block" in h.block(3, 65, 3).get("block", "")

        # Session 1 -> Title -> Reopen Session 2
        h.exit_to_title(timeout=45)
        h.open_world(test_world, seed=54321)
        h.wait(10)

        st_s2 = _parse_res(h.rreturn("scrub status"))
        assert st_s2.get("enabled") is True, f"Scrub setting lost on reopen: {st_s2}"
        assert st_s2.get("disk_client_segments", 0) >= 1, f"Client disk segments lost: {st_s2}"
        assert st_s2.get("disk_server_segments", 0) >= 1, f"Server disk segments lost: {st_s2}"
        assert st_s2.get("disk_min_tick", 10**9) <= t_s1_keep <= st_s2.get("disk_max_tick", -1), (
            f"Session 1 tick {t_s1_keep} not in disk range on reopen: {st_s2}"
        )
        assert st_s2.get("server_min_tick", 10**9) <= t_s1_keep, (
            f"Server min tick lost Session 1 history: {st_s2}"
        )
        assert st_s2.get("min_tick", 10**9) <= t_s1_keep, (
            f"Client min_tick lost Session 1 history: {st_s2}"
        )

        # Make a Session 2 block change so both disk (Session 1) and RAM (Session 2) exist.
        h.command("setblock 5 65 3 minecraft:iron_block")
        h.wait(10)
        st_pre = _parse_res(h.rreturn("scrub status"))

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s
        h.wait(3)
        st_act = _parse_res(h.rreturn("scrub status"))
        hud = _parse_res(h.rreturn("ui scrub_hud"))
        assert hud.get("disk_track_rect", [0, 0, 0, 0])[2] > 2.0, (
            f"HUD did not distinguish Session 1 disk interval from Session 2 RAM: hud={hud}, pre={st_pre}, act={st_act}"
        )
        shot_dir = Path(tempfile.gettempdir()) / "rreturn_e2e_screenshots"
        shot_dir.mkdir(parents=True, exist_ok=True)
        h.raw_send(f"screenshot {shot_dir / 'scrub_cross_restart_hud.png'}")
        h.wait(2)

        _scrub_seek_to_tick(h, t_s1_keep)
        h.wait(3)
        b3_prev = h.block(3, 65, 3)
        b5_prev = h.block(5, 65, 3)
        assert "emerald_block" in b3_prev.get("block", ""), (
            f"Preview into previous session failed to restore emerald_block: {b3_prev}, t_s1={t_s1_keep}, act={st_act}"
        )
        assert "air" in b5_prev.get("block", ""), (
            f"Preview into previous session failed to clear Session 2 iron_block: {b5_prev}, t_s1={t_s1_keep}, pre={st_pre}, act={st_act}"
        )

        h.rreturn("scrub commit")
        h.wait(5)
        assert "emerald_block" in h.block(3, 65, 3).get("block", "")
        assert "air" in h.block(5, 65, 3).get("block", "")
        chest_nbt = str(h.data_get_block(4, 65, 3, "Items"))
        assert "5" in chest_nbt and "diamond" in chest_nbt, f"Chest state wrong after commit: {chest_nbt}"

        # Session 2 commit must also survive another full quit & reopen.
        h.exit_to_title(timeout=45)
        h.open_world(test_world, seed=54321)
        h.wait(8)
        assert "emerald_block" in h.block(3, 65, 3).get("block", ""), (
            "Committed Session 1 block reverted after Session 3 reload!"
        )
        chest_nbt2 = str(h.data_get_block(4, 65, 3, "Items"))
        assert "5" in chest_nbt2 and "diamond" in chest_nbt2, (
            f"Committed Session 1 chest reverted after reload: {chest_nbt2}"
        )
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        try:
            h.exit_to_title(timeout=45)
            h.open_world(orig_world, seed=12345)
            h.rreturn("scrub off")
        except Exception:
            pass
        shutil.rmtree(default_saves_dir() / test_world, ignore_errors=True)


def test_154_scrub_disk_circular_budget_eviction(h):
    """Enforcing disk budget evicts oldest segment groups FIFO while preserving newer rewindable timeline."""
    _setup_scrub(h)
    try:
        h.rreturn("scrub clear")
        h.rreturn("scrub disk_limit_kb clear")
        h.rreturn("scrub history_seconds 30")
        h.command("gamemode creative @s")
        h.tp(0.5, 65.0, 0.5)
        h.wait(6)

        # Accumulate >2 spilled segment groups (~50s with small mutations).
        st_two = {}
        for i in range(90):
            if i % 5 == 0:
                blk = "minecraft:cobblestone" if (i // 5) % 2 == 0 else "minecraft:oak_planks"
                h.command(f"setblock 0 65 4 {blk}")
            h.wait(20)
            if i >= 45:
                st_two = _parse_res(h.rreturn("scrub status"))
                if (
                    st_two.get("disk_client_segments", 0) >= 2
                    and st_two.get("disk_server_segments", 0) >= 2
                    and st_two.get("disk_bytes", 0) > 16384
                ):
                    break

        assert st_two.get("disk_client_segments", 0) >= 2, f"Expected >=2 client segs: {st_two}"
        assert st_two.get("disk_server_segments", 0) >= 2, f"Expected >=2 server segs: {st_two}"
        old_min = st_two["disk_min_tick"]
        old_srv_min = st_two["disk_server_min_tick"]
        old_segs = st_two["disk_segments"]
        two_bytes = st_two["disk_bytes"]

        # Choose ~68% of current 2+ group footprint so oldest group(s) must evict while newest stays under limit.
        budget_kb = max(16, int((two_bytes * 68 // 100) // 1024))
        h.rreturn(f"scrub disk_limit_kb {budget_kb}")
        h.wait(20)

        st_evicted = _parse_res(h.rreturn("scrub status"))
        assert st_evicted["disk_segments"] < old_segs, (
            f"Expected segment eviction below {old_segs}: before={st_two}, after={st_evicted}"
        )
        assert (
            st_evicted["disk_min_tick"] > old_min
            or st_evicted["disk_server_min_tick"] > old_srv_min
        ), f"Expected oldest min tick to advance on FIFO eviction: before={st_two}, after={st_evicted}"
        assert st_evicted["disk_bytes"] <= st_evicted["disk_limit_bytes"], (
            f"Disk usage exceeded budget after eviction: {st_evicted}"
        )

        # Surviving disk tail remains scrubbable.
        surviving_tick = max(st_evicted["disk_min_tick"], st_evicted["disk_server_min_tick"]) + 5
        h.rreturn("scrub start")
        _scrub_seek_to_tick(h, surviving_tick)
        h.wait(2)
        st_active = _parse_res(h.rreturn("scrub status"))
        assert st_active.get("active") is True, f"Expected active scrub on surviving tail: {st_active}"
        h.rreturn("scrub cancel")
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub disk_limit_kb clear")
        h.rreturn("scrub history_seconds 1200")
        h.command("setblock 0 65 4 minecraft:air")
        h.rreturn("scrub clear")
        h.rreturn("scrub off")
        h.wait(2)
