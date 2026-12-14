"""Tests 160-163: Public Mod API CLI, JSON rules, selective blocks/BE/entities/players/globals, and scrub rules."""

import json
import re
from .. import setup_clean_env


def _setup(h):
    st = h.state()
    if st.get("screen") == "title" or st.get("player") is None:
        h.open_world(f"{h.world}_mod_api", seed=12345)
    setup_clean_env(h)


def _json_dumps(obj):
    return json.dumps(obj, separators=(",", ":"))


def _server_tick(h):
    st = h.rreturn("status --json")
    assert isinstance(st, dict) and "game_time" in st, f"Missing game_time in status: {st}"
    return int(st["game_time"])


def _parse_pos(text):
    nums = re.findall(r"[-+]?\d*\.?\d+(?:[eE][-+]?\d+)?", str(text))
    if len(nums) >= 3:
        return [float(nums[0]), float(nums[1]), float(nums[2])]
    return None


def _parse_first_num(text):
    s = str(text)
    if ":" in s:
        s = s.split(":")[-1]
    nums = re.findall(r"[-+]?\d*\.?\d+(?:[eE][-+]?\d+)?", s)
    return float(nums[0]) if nums else None


def _effect_names(h):
    effs = h.state().get("player", {}).get("effects", [])
    out = set()
    for e in effs:
        eid = e.get("id") if isinstance(e, dict) else str(e)
        if eid:
            out.add(eid.removeprefix("minecraft:"))
    return out


def test_160_api_status_plan_slots_and_selective_blocks_and_be(h):
    _setup(h)
    h.rreturn("api rule clear")
    try:
        st = h.rreturn("api status")
        assert isinstance(st, dict), f"Expected JSON status dict: {st}"
        assert st.get("world_active") is True, f"Expected active world: {st}"
        assert st.get("active_rule_count") == 0, f"Expected 0 initial rules: {st}"
        assert "head_state" in st and "current_branch" in st and "head_commit" in st, st

        h.command("fill 1 64 -2 6 64 6 minecraft:stone")
        h.command("fill 1 65 -2 6 67 6 minecraft:air")
        h.command("setblock 4 65 0 minecraft:furnace")
        h.command("setblock 4 65 2 minecraft:furnace")
        h.command("setblock 4 65 4 minecraft:furnace")
        h.wait(2)
        h.command("item replace block 4 65 0 container.0 with minecraft:raw_iron 2")
        h.command("data merge block 4 65 0 {cooking_total_time:200}")
        h.command("item replace block 4 65 2 container.0 with minecraft:raw_copper 3")
        h.command("data merge block 4 65 2 {cooking_total_time:200}")
        h.command("item replace block 4 65 4 container.0 with minecraft:coal 5")
        h.command("data merge block 4 65 4 {cooking_total_time:200}")
        h.wait(4)

        rule_spec = {
            "id": "testapi:blocks_be",
            "priority": 10,
            "blocks": [
                {
                    "region": {"dim": "minecraft:overworld", "min": [2, 65, 0], "max": [2, 65, 0]},
                    "action": "preserve_live",
                    "affect_block_entities": False,
                },
                {
                    "region": {"dim": "minecraft:overworld", "min": [2, 65, 4], "max": [2, 65, 4]},
                    "live_block": "minecraft:lapis_block",
                    "action": "set:minecraft:emerald_block",
                },
                {
                    "region": {"dim": "minecraft:overworld", "center": [2.5, 65.5, 6.5], "radius": 0.9},
                    "action": "preserve_live",
                },
            ],
            "block_entities": [
                {
                    "region": {"dim": "minecraft:overworld", "min": [4, 65, 0], "max": [4, 65, 0]},
                    "block_id": "minecraft:furnace",
                    "action": "restore_items_keep_other",
                },
                {
                    "region": {"dim": "minecraft:overworld", "min": [4, 65, 2], "max": [4, 65, 2]},
                    "block_id": "minecraft:furnace",
                    "action": "keep_items",
                },
                {
                    "region": {"dim": "minecraft:overworld", "min": [4, 65, 4], "max": [4, 65, 4]},
                    "block_id": "minecraft:furnace",
                    "action": {"keep_nbt_keys": ["cooking_total_time"]},
                },
            ],
        }
        reg_msg = str(h.rreturn(f"api rule add {_json_dumps(rule_spec)}"))
        assert "testapi:blocks_be" in reg_msg, f"Failed to register rule: {reg_msg}"

        rules_raw = h.command("rreturn api rules").get("chat", [""])[0]
        rules_list = json.loads(rules_raw)
        assert any(r["id"] == "testapi:blocks_be" and r["block_rules"] == 3 and r["block_entity_rules"] == 3 for r in rules_list), (
            f"Unexpected rules listing: {rules_list}"
        )

        plan = h.rreturn("api plan default checkpoint")
        assert isinstance(plan, dict) and "testapi:blocks_be" in plan.get("active_rules", []), f"Unexpected plan: {plan}"
        assert plan.get("block_rule_count") == 3 and plan.get("block_entity_rule_count") == 3, plan

        save_res = str(h.rreturn("api save main"))
        assert "Saved slot 'main'" in save_res, f"Save failed: {save_res}"
        copy_res = str(h.rreturn("api slot copy main copy_tmp"))
        assert "Copied slot" in copy_res, f"Copy failed: {copy_res}"
        del_res = str(h.rreturn("api slot delete copy_tmp"))
        assert "Deleted slot" in del_res, f"Delete failed: {del_res}"

        h.command("setblock 2 65 0 minecraft:diamond_block")
        h.command("setblock 2 65 2 minecraft:gold_block")
        h.command("setblock 2 65 4 minecraft:lapis_block")
        h.command("setblock 2 65 6 minecraft:iron_block")
        h.command("item replace block 4 65 0 container.0 with minecraft:diamond 1")
        h.command("data merge block 4 65 0 {cooking_total_time:777}")
        h.command("item replace block 4 65 2 container.0 with minecraft:gold_ingot 4")
        h.command("data merge block 4 65 2 {cooking_total_time:888}")
        h.command("item replace block 4 65 4 container.0 with minecraft:emerald 2")
        h.command("data merge block 4 65 4 {cooking_total_time:999}")
        h.wait(4)

        rb_res = str(h.rreturn("api rollback main"))
        assert "Rolled back" in rb_res or "Откат" in rb_res or rb_res, rb_res
        h.wait(8)

        assert "diamond_block" in h.block(2, 65, 0).get("block", ""), f"Box preserve_live failed: {h.block(2, 65, 0)}"
        assert h.block(2, 65, 2).get("block") == "minecraft:air", f"Outside box did not rewind: {h.block(2, 65, 2)}"
        assert "emerald_block" in h.block(2, 65, 4).get("block", ""), f"SetBlockId failed: {h.block(2, 65, 4)}"
        assert "iron_block" in h.block(2, 65, 6).get("block", ""), f"Sphere preserve_live failed: {h.block(2, 65, 6)}"

        f0_items = h.data_get_block(4, 65, 0, "Items")
        f0_cook = _parse_first_num(h.data_get_block(4, 65, 0, "cooking_total_time"))
        assert "raw_iron" in f0_items and "diamond" not in f0_items, f"restore_items_keep_other items failed: {f0_items}"
        assert f0_cook is not None and int(round(f0_cook)) == 777, f"restore_items_keep_other kept cook failed: {f0_cook}"

        f2_items = h.data_get_block(4, 65, 2, "Items")
        f2_cook = _parse_first_num(h.data_get_block(4, 65, 2, "cooking_total_time"))
        assert "gold_ingot" in f2_items and "raw_copper" not in f2_items, f"keep_items items failed: {f2_items}"
        assert f2_cook is not None and int(round(f2_cook)) == 200, f"keep_items cook rewind failed: {f2_cook}"

        f4_items = h.data_get_block(4, 65, 4, "Items")
        f4_cook = _parse_first_num(h.data_get_block(4, 65, 4, "cooking_total_time"))
        assert "coal" in f4_items and "emerald" not in f4_items, f"keep_nbt_keys rewound items failed: {f4_items}"
        assert f4_cook is not None and int(round(f4_cook)) == 999, f"keep_nbt_keys cook failed: {f4_cook}"

        # Disable rule -> rollback rewinds (2, 65, 0) to air; one-shot override preserves blocks!
        assert "enabled=false" in str(h.rreturn("api rule disable testapi:blocks_be"))
        h.rreturn("api rollback default")
        h.wait(6)
        assert h.block(2, 65, 0).get("block") == "minecraft:air", "Disabled rule still ran"

        h.command("setblock 2 65 2 minecraft:obsidian")
        h.wait(2)
        h.rreturn('api rollback default {"policy":{"world_blocks":false}}')
        h.wait(6)
        assert "obsidian" in h.block(2, 65, 2).get("block", ""), "One-shot rollback override world_blocks=false failed"
    finally:
        h.rreturn("api rule clear")
        h.command("fill 1 65 -2 6 67 6 minecraft:air")


def test_161_api_selective_entities_and_overrides(h):
    _setup(h)
    h.rreturn("api rule clear")
    try:
        h.command("fill -4 64 -4 16 64 16 minecraft:stone")
        h.command("summon minecraft:zombie 3.5 65.0 0.5 {Tags:['rew_z'],NoAI:1b,PersistenceRequired:1b}")
        h.command("summon minecraft:zombie 5.5 65.0 0.5 {Tags:['part_z'],NoAI:1b,PersistenceRequired:1b,Health:20.0f}")
        h.command("summon minecraft:cow 1.5 65.0 2.5 {Tags:['miss_only','miss_k'],CustomName:\"MissKilled\",NoAI:1b,PersistenceRequired:1b}")
        h.command("summon minecraft:cow 3.5 65.0 2.5 {Tags:['miss_only','miss_m'],CustomName:\"MissMoved\",NoAI:1b,PersistenceRequired:1b}")
        h.command("summon minecraft:sheep -2.5 65.0 0.5 {Tags:['del_both'],NoAI:1b,PersistenceRequired:1b}")
        h.wait(6)
        assert h.has_entity("@e[tag=miss_k]"), "MissKilled cow failed to spawn"
        assert h.has_entity("@e[tag=miss_m]"), "MissMoved cow failed to spawn"

        rule_spec = {
            "id": "testapi:entities",
            "priority": 10,
            "entities": [
                {"selector": {"tag": "keep_live"}, "action": "preserve_live"},
                {"selector": {"custom_name": "NamedKeep"}, "action": "preserve_live"},
                {"selector": {"tag": "miss_only"}, "action": "restore_missing_only"},
                {"selector": {"tag": "del_both"}, "action": "remove_both"},
                {
                    "selector": {"tag": "part_z"},
                    "action": {
                        "partial": {
                            "presence": True,
                            "position": True,
                            "velocity": False,
                            "rotation": False,
                            "health": False,
                            "ai_and_brain": False,
                            "nbt_and_equipment": False,
                        }
                    },
                },
            ],
        }
        reg_msg = str(h.rreturn(f"api rule add {_json_dumps(rule_spec)}"))
        assert "testapi:entities" in reg_msg, reg_msg

        h.rreturn("api save default")
        h.wait(4)

        h.command("kill @e[tag=rew_z]")
        h.command("kill @e[tag=miss_k]")
        h.command("tp @e[tag=miss_m] 12.5 65.0 4.5")
        h.command("tp @e[tag=part_z] 14.5 65.0 0.5")
        h.command("data merge entity @e[tag=part_z,limit=1] {Health:7.0f}")
        h.command("summon minecraft:pig 0.5 65.0 -2.5 {Tags:['keep_live'],NoAI:1b,PersistenceRequired:1b}")
        h.command("summon minecraft:chicken 2.5 65.0 -2.5 {Tags:['named_live'],CustomName:\"NamedKeep\",NoAI:1b,PersistenceRequired:1b}")
        h.wait(6)

        h.rreturn("api rollback default")
        h.wait(8)

        assert h.has_entity("@e[tag=rew_z]"), "Default zombie did not rewind back"
        assert h.has_entity("@e[tag=keep_live]"), "preserve_live pig was wrongly deleted"
        assert h.has_entity("@e[tag=named_live]"), "custom_name preserve_live chicken was deleted"
        assert h.has_entity("@e[tag=miss_k]"), "restore_missing_only did not resurrect killed cow"
        assert h.has_entity("@e[tag=miss_m]"), "restore_missing_only lost moved cow"
        moved_pos = _parse_pos(h.data_get_entity("@e[tag=miss_m,limit=1]", "Pos"))
        assert moved_pos and moved_pos[0] > 10.0, f"restore_missing_only rewound live moved cow: {moved_pos}"
        assert not h.has_entity("@e[tag=del_both]"), "remove_both sheep still present"

        pz_pos = _parse_pos(h.data_get_entity("@e[tag=part_z,limit=1]", "Pos"))
        pz_hp = _parse_first_num(h.data_get_entity("@e[tag=part_z,limit=1]", "Health"))
        assert pz_pos and abs(pz_pos[0] - 5.5) < 1.0, f"partial position=true did not rewind: {pz_pos}"
        assert pz_hp is not None and 5.0 <= pz_hp <= 9.0, f"partial health=false overwrote live health: {pz_hp}"
    finally:
        h.rreturn("api rule clear")
        h.command("kill @e[type=!player,distance=..64]")


def test_162_api_selective_player_and_globals(h):
    _setup(h)
    h.rreturn("api rule clear")
    try:
        h.command("item replace entity @s hotbar.0 with minecraft:stone 1")
        h.command("item replace entity @s inventory.0 with minecraft:iron_ingot 4")
        h.command("item replace entity @s armor.chest with minecraft:iron_chestplate 1")
        h.command("effect give @s minecraft:haste 120 0 true")
        h.command("damage @s 6 minecraft:generic")
        h.wait(4)
        hp_snap = h.state().get("player", {}).get("health", 20.0)
        assert hp_snap < 17.0, f"Failed to lower player health before save: {hp_snap}"

        h.command("gamerule minecraft:random_tick_speed 3")
        h.command("scoreboard objectives add api_keep dummy")
        h.command("scoreboard objectives add api_rew dummy")
        h.command("scoreboard players set #v api_keep 10")
        h.command("scoreboard players set #v api_rew 10")
        h.command("data merge storage test:keep {num:1}")
        h.command("data merge storage test:rew {num:1}")
        h.wait(3)

        rule_spec = {
            "id": "testapi:player_globals",
            "priority": 10,
            "players": [
                {
                    "selector": "anchors",
                    "health": "keep_higher",
                    "inventory": "keep_hotbar",
                    "effects": {"keep_matching": "minecraft:speed"},
                }
            ],
            "globals": [
                {"kind": "gamerule", "pattern": "random_tick_speed", "action": "preserve_live"},
                {"kind": "scoreboard", "pattern": "api_keep", "action": "preserve_live"},
                {"kind": "command_storage", "pattern": "test:keep", "action": "preserve_live"},
            ],
        }
        reg_msg = str(h.rreturn(f"api rule add {_json_dumps(rule_spec)}"))
        assert "testapi:player_globals" in reg_msg, reg_msg

        h.rreturn("api save default")
        h.wait(3)

        h.command("item replace entity @s hotbar.0 with minecraft:emerald 3")
        h.command("item replace entity @s inventory.0 with minecraft:diamond 2")
        h.command("item replace entity @s armor.chest with minecraft:diamond_chestplate 1")
        h.command("effect give @s minecraft:speed 120 0 true")
        h.command("effect give @s minecraft:instant_health 1 10 true")
        h.command("gamerule minecraft:random_tick_speed 17")
        h.command("scoreboard players set #v api_keep 99")
        h.command("scoreboard players set #v api_rew 99")
        h.command("data merge storage test:keep {num:77}")
        h.command("data merge storage test:rew {num:77}")
        h.wait(4)

        h.rreturn("api rollback default")
        h.wait(8)

        counts = h.inventory().get("counts", {})
        assert counts.get("minecraft:emerald") == 3, f"keep_hotbar failed: {counts}"
        assert counts.get("minecraft:iron_ingot") == 4 and counts.get("minecraft:diamond", 0) == 0, (
            f"keep_hotbar did not rewind main slot: {counts}"
        )
        assert counts.get("minecraft:iron_chestplate") == 1, f"keep_hotbar should rewind armor: {counts}"

        effs = _effect_names(h)
        assert "speed" in effs and "haste" in effs, f"keep_matching effects failed: {effs}"

        hp_after = h.state().get("player", {}).get("health", 0.0)
        assert hp_after >= 18.5, f"keep_higher health failed: {hp_after}"

        gr_chat = " ".join(h.command("gamerule minecraft:random_tick_speed").get("chat", []))
        assert "17" in gr_chat, f"Selective gamerule preserve_live failed: {gr_chat}"

        sb_keep = _parse_first_num(h.command("scoreboard players get #v api_keep").get("chat", [""])[0])
        sb_rew = _parse_first_num(h.command("scoreboard players get #v api_rew").get("chat", [""])[0])
        assert sb_keep == 99 and sb_rew == 10, f"Selective scoreboard failed: keep={sb_keep}, rew={sb_rew}"

        st_keep = h.command("data get storage test:keep num").get("chat", [""])[0]
        st_rew = h.command("data get storage test:rew num").get("chat", [""])[0]
        assert "77" in str(st_keep) and "1" in str(st_rew), f"Selective storage failed: keep={st_keep}, rew={st_rew}"

        # Also test keep_matching_items + keep_armor_and_offhand + exclude_matching in a quick second pass
        h.rreturn("api rule clear")
        rule2 = {
            "id": "testapi:player_items_excl",
            "players": [
                {
                    "selector": "all",
                    "inventory": {"keep_matching_items": "minecraft:nether_star"},
                    "effects": {"exclude_matching": "minecraft:poison"},
                }
            ],
        }
        h.rreturn(f"api rule add {_json_dumps(rule2)}")
        h.command("clear @s")
        h.command("effect clear @s")
        h.command("effect give @s minecraft:poison 120 0 true")
        h.command("item replace entity @s inventory.0 with minecraft:coal 5")
        h.wait(3)
        h.rreturn("api save default")
        h.command("item replace entity @s inventory.2 with minecraft:nether_star 1")
        h.wait(3)
        h.rreturn("api rollback default")
        h.wait(6)
        counts2 = h.inventory().get("counts", {})
        assert counts2.get("minecraft:nether_star") == 1 and counts2.get("minecraft:coal") == 5, (
            f"keep_matching_items failed: {counts2}"
        )
        assert "poison" not in _effect_names(h), f"exclude_matching poison remained: {_effect_names(h)}"
    finally:
        h.rreturn("api rule clear")
        h.command("gamerule minecraft:random_tick_speed 3")
        h.command("scoreboard objectives remove api_keep")
        h.command("scoreboard objectives remove api_rew")
        h.command("effect clear @s")
        h.command("clear @s")


def test_163_api_scrub_cli_and_scrub_only_rules(h):
    _setup(h)
    h.rreturn("api rule clear")
    try:
        h.rreturn("scrub on")
        h.command("fill 2 65 6 2 65 8 minecraft:air")
        h.command("item replace entity @s hotbar.0 with minecraft:stone 1")
        h.rreturn("set")
        h.wait(6)

        t_before = _server_tick(h)
        h.wait(4)

        scrub_rule = {
            "id": "testapi:scrub_only",
            "mode": "scrub",
            "blocks": [
                {
                    "region": {"dim": "minecraft:overworld", "min": [2, 65, 6], "max": [2, 65, 6]},
                    "action": "preserve_live",
                }
            ],
            "players": [{"selector": "anchors", "inventory": "keep_hotbar"}],
        }
        h.rreturn(f"api rule add {_json_dumps(scrub_rule)}")

        h.command("setblock 2 65 6 minecraft:emerald_block")
        h.command("setblock 2 65 8 minecraft:redstone_block")
        h.command("item replace entity @s hotbar.0 with minecraft:diamond 9")
        h.wait(8)

        start_msg = str(h.rreturn("api scrub start"))
        assert "Scrub started" in start_msg, f"Unexpected api scrub start response: {start_msg}"

        seek_msg = str(h.rreturn(f"api scrub seek {t_before}"))
        assert "Scrub cursor at" in seek_msg, f"Unexpected api scrub seek response: {seek_msg}"

        commit_msg = str(h.rreturn('api scrub commit {"silent_chat":true}'))
        assert "Scrub committed" in commit_msg, f"Unexpected api scrub commit response: {commit_msg}"
        h.wait(6)

        assert "emerald_block" in h.block(2, 65, 6).get("block", ""), (
            f"Scrub-only block rule did not preserve emerald_block: {h.block(2, 65, 6)}"
        )
        assert h.block(2, 65, 8).get("block") == "minecraft:air", (
            f"Unprotected block did not scrub rewind: {h.block(2, 65, 8)}"
        )
        assert h.inventory().get("counts", {}).get("minecraft:diamond") == 9, (
            f"Scrub-only keep_hotbar failed: {h.inventory()}"
        )

        # Normal checkpoint rollback must ignore mode='scrub' rule!
        h.rreturn("load")
        h.wait(6)
        assert h.block(2, 65, 6).get("block") == "minecraft:air", (
            "mode='scrub' rule leaked into normal checkpoint rollback!"
        )
    finally:
        h.rreturn("api scrub cancel")
        h.rreturn("scrub off")
        h.rreturn("api rule clear")
        h.command("fill 2 65 6 2 65 8 minecraft:air")
        h.command("clear @s")
