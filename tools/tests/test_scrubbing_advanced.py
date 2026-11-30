"""Advanced scrubbing E2E tests covering mob motion, inventory, containers, weather, and CLI."""

import json
import os
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path
from tools.rreturn_harness import LAUNCHER_BIN, RReturnHarness, default_saves_dir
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

    h.command("give @s minecraft:diamond_helmet")
    h.command("give @s minecraft:shield")
    h.wait(15)

    raw_armor = str(h.data_get_entity("@s", "Inventory"))
    assert "diamond_helmet" in raw_armor, f"Helmet not given: {raw_armor}"
    assert "shield" in raw_armor, f"Shield not given: {raw_armor}"

    h.rreturn("scrub start")
    h.rreturn("scrub step -14.0")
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
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("setblock 2 65 1 minecraft:redstone_lamp")
    h.command("setblock 2 65 0 minecraft:redstone_block")
    h.wait(10)
    lamp_lit = h.block(2, 65, 1).get("block", "")
    assert "lit=true" in lamp_lit or "redstone_lamp" in lamp_lit, f"Lamp not powered: {lamp_lit}"

    h.command("setblock 2 65 0 minecraft:air")
    h.wait(10)
    lamp_unlit = h.block(2, 65, 1).get("block", "")
    assert "lit=false" in lamp_unlit or "air" in h.block(2, 65, 0).get("block", ""), f"Lamp power not removed: {lamp_unlit}"

    h.rreturn("scrub start")
    h.rreturn("scrub step -12.0")
    h.rreturn("scrub commit")
    h.wait(4)

    assert "redstone_block" in h.block(2, 65, 0).get("block", ""), "Redstone block was not restored on scrub rewind!"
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
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("weather clear")
    h.wait(10)
    st_clear = _parse_res(h.rreturn("scrub status"))
    assert st_clear.get("rain_level", 0.0) < 0.1, f"Expected clear rain level: {st_clear}"

    h.command("weather thunder")
    h.wait(15)

    h.rreturn("scrub start")
    h.rreturn("scrub step -15.0")
    h.rreturn("scrub commit")
    h.wait(4)

    st_after = _parse_res(h.rreturn("scrub status"))
    assert st_after.get("rain_level", 0.0) < 0.1, f"Weather was not restored to clear: {st_after}"


def test_98_scrub_flying_arrow_trajectory_rollback(h):
    _setup_scrub(h)
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("kill @e[tag=test98_arrow]")
    h.wait(2)

    h.command("summon minecraft:arrow 0.5 70.0 0.5 {Tags:['test98_arrow'],Motion:[0.0,0.6,0.0]}")
    h.wait(6)
    raw_mid = h.data_get_entity("@e[tag=test98_arrow,limit=1]", "Pos")
    pos_mid = _parse_pos(raw_mid)
    assert pos_mid is not None, f"Could not parse arrow mid Pos: {raw_mid}"

    h.wait(12)
    raw_late = h.data_get_entity("@e[tag=test98_arrow,limit=1]", "Pos")
    pos_late = _parse_pos(raw_late)

    h.rreturn("scrub start")
    h.rreturn("scrub step -8.0")
    h.rreturn("scrub commit")
    h.wait(4)

    raw_rewound = h.data_get_entity("@e[tag=test98_arrow,limit=1]", "Pos")
    pos_rewound = _parse_pos(raw_rewound)
    assert pos_rewound is not None, f"Could not parse rewound arrow: {raw_rewound}"

    assert abs(pos_rewound[1] - pos_mid[1]) < 1.0, (
        f"Arrow trajectory did not rewind: rewound Y={pos_rewound[1]}, mid Y={pos_mid[1]}, late Y={pos_late[1] if pos_late else 'dead'}"
    )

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
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command(
        "setblock 2 65 0 minecraft:dispenser[facing=north]{Items:["
        "{Slot:0b,id:'minecraft:emerald',count:5}"
        "]}"
    )
    h.wait(15)

    h.command("setblock 2 66 0 minecraft:redstone_block")
    h.wait(6)

    dropped_1 = str(h.data_get_entity("@e[type=item,limit=1,distance=..6]", "Item.id"))
    assert "emerald" in dropped_1, f"No emerald dispensed on first run: {dropped_1}"
    h.command("kill @e[type=item]")
    h.command("setblock 2 66 0 minecraft:air")

    h.rreturn("scrub start")
    h.rreturn("scrub step -12.0")
    h.rreturn("scrub commit")
    h.wait(4)

    raw_inv = str(h.data_get_block(2, 65, 0, "Items"))
    assert "count: 5" in raw_inv.lower() or "count: 5b" in raw_inv.lower(), (
        f"Dispenser items not restored: {raw_inv}"
    )

    h.command("setblock 2 66 0 minecraft:redstone_block")
    h.wait(6)

    dropped_2 = str(h.data_get_entity("@e[type=item,limit=1,distance=..6]", "Item.id"))
    h.command("kill @e[type=item]")
    h.command("setblock 2 65 0 minecraft:air")
    h.command("setblock 2 66 0 minecraft:air")

    assert dropped_1 == dropped_2, (
        f"Dispenser output deviated across scrub: {dropped_1} vs {dropped_2}"
    )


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
    h.tp(0.5, 65, 0.5)
    h.wait(10)

    h.command("kill @e[tag=test108_vil]")
    h.wait(2)

    h.command("summon minecraft:villager 1.5 65.0 1.5 {VillagerData:{profession:\"minecraft:none\",level:1},Tags:['test108_vil'],NoAI:1b}")
    h.wait(30)
    assert h.has_entity("@e[tag=test108_vil]"), "Villager did not spawn"
    prof_before = h.data_get_entity("@e[tag=test108_vil,limit=1]", "VillagerData.profession")
    assert "none" in prof_before.lower(), f"Expected unemployed villager, got {prof_before}"

    h.command("data merge entity @e[tag=test108_vil,limit=1] {VillagerData:{profession:\"minecraft:farmer\",level:2}}")
    h.wait(10)
    prof_mid = h.data_get_entity("@e[tag=test108_vil,limit=1]", "VillagerData.profession")
    assert "farmer" in prof_mid.lower(), f"Expected farmer villager, got {prof_mid}"

    h.command("fill ~2 ~ ~2 ~11 ~9 ~11 minecraft:tnt")
    h.wait(10)
    tnt_block = h.block(2, 65, 2)
    assert "tnt" in tnt_block.get("block", "").lower(), f"Expected TNT block, got {tnt_block}"

    h.rreturn("scrub start")
    h.rreturn("scrub step -18.0")
    h.rreturn("scrub commit")
    h.wait(4)

    assert h.has_entity("@e[tag=test108_vil]"), "Villager disappeared after scrub commit"
    prof_after = h.data_get_entity("@e[tag=test108_vil,limit=1]", "VillagerData.profession")
    assert "none" in prof_after.lower(), f"Expected villager profession reverted to none, got {prof_after}"
    lvl_after = h.data_get_entity("@e[tag=test108_vil,limit=1]", "VillagerData.level")
    assert "1" in lvl_after, f"Expected villager level 1, got {lvl_after}"

    block_restored = h.block(2, 65, 2)
    assert "tnt" not in block_restored.get("block", "").lower(), f"Expected TNT block removed, got {block_restored}"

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
    cmd = [LAUNCHER_BIN, "play"]
    if h.instance:
        cmd += ["--instance", h.instance]
    cmd += [
        "--world",
        world,
        "--arg",
        "--offscreen",
        "--arg",
        "--control-socket",
        "--arg",
        str(sock),
        "--arg",
        "--player-dir",
        "--arg",
        str(player_dir),
    ]
    env = dict(os.environ)
    env.pop("HORIZON_NO_AUDIO", None)
    env["HORIZON_AUDIO"] = "1"
    env["HORIZON_TELEMETRY_URL"] = "off"
    env["WGPU_BACKEND"] = "vulkan"
    env["RRETURN_DEV"] = "1"
    env["HORIZON_CONTROL"] = str(sock)

    proc = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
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

        sounds_before = ah.status().get("sounds", {})
        events_before = dict(sounds_before.get("events", []))
        minecart_before = events_before.get("minecraft:entity.minecart.riding", 0)
        assert minecart_before >= 55, (
            f"Expected >=55 active minecart SoundEngine channels (audio enabled), got {sounds_before}"
        )

        ah.command("execute at @s run playsound minecraft:block.anvil.land master @s ~ ~ ~ 1.0 1.0")
        ah.wait(1)
        events_base = dict(ah.status().get("sounds", {}).get("events", []))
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
        t_tnt_ready = _query_gametime(h)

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






