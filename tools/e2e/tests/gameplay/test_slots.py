"""Test 11: Timeline branching with named slots."""

import json
import os
import shutil
import struct
import tempfile
import time
from pathlib import Path
from tools.e2e.rreturn_harness import default_saves_dir
from .. import setup_clean_env


def test_11_slots_branching(h):
    setup_clean_env(h)

    # 1. Branch creation & isolated history switching ("save <branch>" + "load <branch>")
    h.tp(50.5, 75.0, 50.5)
    h.wait(8)
    h.rreturn("save slot_alpha")
    h.wait(4)

    h.tp(0.5, 75.0, 0.5)
    h.wait(8)
    h.rreturn("save slot_beta")
    h.wait(4)

    blist = h.rreturn("branch list")
    branch_names = [b["name"] for b in blist.get("branches", [])]
    assert "slot_alpha" in branch_names, f"slot_alpha missing from branches: {blist}"
    assert "slot_beta" in branch_names, f"slot_beta missing from branches: {blist}"

    h.rreturn("load slot_alpha")
    h.wait(8)
    pos_a = h.state()["player"]["position"]
    assert abs(pos_a[0] - 50.5) < 1.5 and abs(pos_a[2] - 50.5) < 1.5, f"Did not rewind to alpha: {pos_a}"

    h.rreturn("load slot_beta")
    h.wait(8)
    pos_b = h.state()["player"]["position"]
    assert abs(pos_b[0] - 0.5) < 1.5 and abs(pos_b[2] - 0.5) < 1.5, f"Did not rewind to beta: {pos_b}"

    # 2. Invalid branch name rejection & read-only storage I/O guard
    invalid_res = h.rreturn("branch create ../bad")
    assert "Invalid branch name" in str(invalid_res), f"Invalid branch name was not rejected: {invalid_res}"

    h.tp(25.5, 75.0, 25.5)
    h.wait(4)
    h.rreturn("save slot_io_guard")
    h.wait(4)
    commits_dir = default_saves_dir(h.instance) / h.world / "rreturn" / "commits"
    if commits_dir.is_dir() and hasattr(os, "geteuid") and os.geteuid() != 0:
        h.tp(60.5, 75.0, 60.5)
        h.wait(4)
        os.chmod(commits_dir, 0o555)
        try:
            io_res = h.rreturn("save slot_io_guard")
        finally:
            os.chmod(commits_dir, 0o755)
        err_text = str(io_res).lower()
        assert "failed" in err_text or "ошибка" in err_text or "i/o" in err_text, (
            f"Unwritable commit did not report I/O failure: {io_res}"
        )
        h.rreturn("load slot_io_guard")
        h.wait(6)
        pos_guard = h.state()["player"]["position"]
        assert abs(pos_guard[0] - 25.5) < 1.5 and abs(pos_guard[2] - 25.5) < 1.5, (
            f"Known-good commit corrupted after I/O failure: {pos_guard}"
        )

    # 3. Detached HEAD checkout, detached child commit, and rescuing into a new branch
    h.rreturn("switch -c git_work")
    h.tp(15.5, 75.0, 15.5)
    h.wait(4)
    h.rreturn("commit First git commit")
    h.wait(4)
    first_cid = h.rreturn("status --json")["head_commit"]
    h.tp(35.5, 75.0, 35.5)
    h.wait(4)
    h.rreturn("commit Second git commit")
    h.wait(4)
    second_cid = h.rreturn("status --json")["head_commit"]
    assert first_cid != second_cid

    h.rreturn("checkout HEAD~1")
    h.wait(6)
    st_det = h.rreturn("status --json")
    assert st_det.get("head_state") == "detached", f"Expected Detached HEAD: {st_det}"
    assert st_det.get("head_commit") == first_cid, f"Expected first commit active: {st_det}"
    pos_det = h.state()["player"]["position"]
    assert abs(pos_det[0] - 15.5) < 1.5, f"Checkout HEAD~1 did not restore first commit pos: {pos_det}"

    # Commit in Detached HEAD must leave git_work untouched.
    h.tp(45.5, 75.0, 45.5)
    h.wait(4)
    h.rreturn("commit Detached experiment")
    h.wait(4)
    st_det2 = h.rreturn("status --json")
    assert st_det2.get("head_state") == "detached", st_det2
    detached_cid = st_det2.get("head_commit")
    assert detached_cid not in (first_cid, second_cid)
    bmap = {b["name"]: b for b in h.rreturn("branch list").get("branches", [])}
    assert bmap["git_work"]["tip_commit"] == second_cid, f"git_work tip moved during detached commit: {bmap}"

    # Create a branch from Detached HEAD without rolling back live progress.
    h.rreturn("switch -c detached_rescue")
    h.wait(2)
    st_res = h.rreturn("status --json")
    assert st_res.get("head_state") == "branch" and st_res.get("current_branch") == "detached_rescue", st_res
    assert st_res.get("head_commit") == detached_cid, st_res

    # 4. Isolated autosave branch must not hijack user HEAD (restore safe HP and ground state first).
    h.command("tp @s 0.5 65.0 0.5")
    h.command("kill @e[type=!player,distance=..16]")
    h.command("effect clear @s")
    h.wait(4)
    for _ in range(15):
        p = h.state().get("player", {})
        pos = p.get("position", [999.0, 999.0, 999.0])
        at_platform = abs(pos[0] - 0.5) < 2.0 and abs(pos[1] - 65.0) < 2.0 and abs(pos[2] - 0.5) < 2.0
        if p.get("health", 0) >= 19.5 and p.get("on_ground", False) and at_platform:
            break
        h.command("effect give @s minecraft:instant_health 1 10 true")
        h.wait(2)
    h.command("effect clear @s")
    h.wait(2)
    h.rreturn("branch delete autosave")
    h.rreturn("autosave on 300")
    for _ in range(10):
        bl = {b["name"]: b for b in h.rreturn("branch list").get("branches", [])}
        if "autosave" in bl and bl["autosave"].get("tip_commit"):
            break
        h.wait(4)
    bl = {b["name"]: b for b in h.rreturn("branch list").get("branches", [])}
    assert "autosave" in bl and bl["autosave"].get("tip_commit"), f"autosave branch not created: {bl}"
    st_auto = h.rreturn("status --json")
    assert st_auto.get("current_branch") == "detached_rescue", (
        f"Autosave hijacked player HEAD: {st_auto}"
    )
    h.rreturn("autosave off")

    # 5. Every branch (including main, active, and last) can be deleted; next commit recreates main.
    h.rreturn("branch switch main")
    all_branches = [b["name"] for b in h.rreturn("branch list").get("branches", [])]
    for bname in all_branches:
        del_out = str(h.rreturn(f"branch delete {bname}"))
        assert "Deleted branch" in del_out, f"Failed deleting branch {bname}: {del_out}"
    bl_empty = h.rreturn("branch list")
    assert bl_empty.get("branches") == [] and bl_empty.get("head_state") == "none", bl_empty
    gc_out = h.rreturn("gc")
    assert isinstance(gc_out, dict), f"gc returned unexpected output: {gc_out}"

    h.rreturn("commit Fresh main after full delete")
    h.wait(4)
    st_reborn = h.rreturn("status --json")
    assert st_reborn.get("head_state") == "branch" and st_reborn.get("current_branch") == "main", st_reborn
    assert st_reborn.get("head_commit"), st_reborn


def test_41_disk_checkpoint_reopen_and_rollback(h):
    setup_clean_env(h)
    h.tp(2400.5, 65.0, 2400.5)
    h.command("fill 2397 64 2397 2403 64 2403 minecraft:stone")
    h.command("fill 2397 65 2397 2403 70 2403 minecraft:air")
    h.command("kill @e[tag=rreturn_disk_golem]")
    h.command("kill @e[tag=rreturn_disk_drop]")
    h.command("setblock 2400 65 2402 minecraft:oak_log")
    h.command("setblock 2400 66 2402 minecraft:oak_log")
    h.command("summon minecraft:iron_golem 2402.5 65.0 2400.5 {NoAI:1b,Tags:['rreturn_disk_golem']}")
    h.wait(6)

    hp_before = h.data_get_entity("@e[tag=rreturn_disk_golem,limit=1]", "Health")

    h.rreturn("set")
    h.wait(6)

    h.command("setblock 2400 65 2402 minecraft:air")
    h.command("setblock 2400 66 2402 minecraft:air")
    h.command("summon minecraft:item 2400.5 65.0 2402.5 {Item:{id:'minecraft:oak_log',count:2},Tags:['rreturn_disk_drop']}")
    h.command("damage @e[tag=rreturn_disk_golem,limit=1] 10 minecraft:player_attack by @s")
    h.wait(4)

    b_mod = h.block(2400, 65, 2402)
    assert "air" in b_mod.get("block", ""), f"Oak log was not broken: {b_mod}"
    hp_hurt = h.data_get_entity("@e[tag=rreturn_disk_golem,limit=1]", "Health")
    assert hp_hurt != hp_before, f"Golem did not take damage: {hp_hurt}"

    h.rreturn("purge_memory")
    h.wait(4)

    h.rreturn("load")
    h.wait(10)

    b_restored_1 = h.block(2400, 65, 2402)
    b_restored_2 = h.block(2400, 66, 2402)
    assert b_restored_1.get("loaded") is True, f"Chunk was dropped/xray after disk rollback: {b_restored_1}"
    assert "oak_log" in b_restored_1.get("block", ""), f"Bottom oak log not restored from disk checkpoint: {b_restored_1}"
    assert "oak_log" in b_restored_2.get("block", ""), f"Top oak log not restored from disk checkpoint: {b_restored_2}"
    assert not h.has_entity("@e[tag=rreturn_disk_drop]"), "Dropped oak logs remained after disk rollback"

    hp_restored = h.data_get_entity("@e[tag=rreturn_disk_golem,limit=1]", "Health")
    assert hp_restored == hp_before, f"Golem health not restored from disk checkpoint: {hp_restored} vs {hp_before}"
    anger = h.data_get_entity("@e[tag=rreturn_disk_golem,limit=1]", "AngerTime")
    assert (
        "не найдены" in anger.lower()
        or "no entity" in anger.lower()
        or "found no" in anger.lower()
        or " 0" in anger
    ), f"Golem remained angry after disk rollback: {anger}"

    h.command("setblock 2401 65 2401 minecraft:torch")
    h.wait(3)
    assert "torch" in h.block(2401, 65, 2401).get("block", ""), "Torch was not placed for second rollback"

    h.rreturn("load")
    h.wait(6)
    assert "torch" not in h.block(2401, 65, 2401).get("block", ""), "Second rollback after disk hydration failed to remove torch"

    h.command("effect give @s minecraft:speed 120 1")
    h.command("worldborder center 2400 2400")
    h.command("worldborder set 500")
    h.wait(3)
    h.rreturn("set")
    h.wait(2)
    h.command("effect clear @s")
    h.command("worldborder set 2000")
    h.wait(2)
    h.rreturn("purge_memory")
    h.wait(2)
    h.rreturn("load")
    h.wait(6)
    eff_restored = h.data_get_entity("@s", "active_effects")
    assert "speed" in eff_restored, f"Player speed effect not preserved across disk reload: {eff_restored}"
    wb_res = h.command("worldborder get").get("chat", [])
    assert any("500" in line for line in wb_res), f"WorldBorder not preserved across disk reload: {wb_res}"
    h.command("effect clear @s")
    h.command("worldborder center 0 0")
    h.command("worldborder set 59999968")

    ground = h.block(2400, 64, 2400)
    assert ground.get("loaded") is True and "air" not in ground.get("block", ""), f"Ground became xray air: {ground}"

    h.command("kill @e[tag=rreturn_disk_golem]")
    h.command("fill 2397 65 2397 2403 70 2403 minecraft:air")
    h.tp(0.5, 65.0, 0.5)
    h.wait(4)


def test_44_disk_checkpoint_singleplayer_uuid_fallback(h):
    import struct
    import zlib
    setup_clean_env(h)
    h.tp(500.5, 65.0, 500.5)
    h.command("fill 498 64 498 502 64 502 minecraft:stone")
    h.command("fill 498 65 498 502 70 502 minecraft:air")
    h.command("tp @s 500.5 65.0 500.5")
    h.command("effect give @s minecraft:instant_health 1 10 true")
    h.wait(4)
    h.command("effect clear @s")
    h.wait(4)
    hp_saved = h.state()["player"]["health"]
    live_uuid = h.rreturn("json")["player"]["uuid"]
    h.rreturn("set")
    h.wait(4)
    bl_44 = h.rreturn("branch list")
    head_cid = h.rreturn("status --json").get("head_commit")
    assert head_cid, f"Expected head_commit after set: {bl_44}"

    cp_file = (
        default_saves_dir(h.instance)
        / h.world
        / "rreturn"
        / "commits"
        / head_cid
        / "tree"
        / "checkpoint.rrsn"
    )
    assert cp_file.is_file(), f"checkpoint.rrsn not found at {cp_file}"

    raw = bytearray(cp_file.read_bytes())
    magic, ver, _codec, _gt, _ts, _gcnt, core_len, _core_crc, _lraw, _lstored, _lcrc = struct.unpack(
        "<4sHHqQIIIIII", raw[:48]
    )
    assert magic == b"RRSN" and ver == 2, f"Invalid RRSN header: {magic!r} v{ver}"
    core = bytearray(raw[48 : 48 + core_len])
    live_bytes = bytes.fromhex(live_uuid)
    dummy_bytes = bytes.fromhex("3bfd098ae4013b628300bbcb64541035")
    assert live_bytes in core, f"Player UUID {live_uuid} not found in RRSN core section"
    core = bytearray(bytes(core).replace(live_bytes, dummy_bytes))
    new_crc = zlib.crc32(core) & 0xFFFFFFFF
    raw[32:36] = struct.pack("<I", new_crc)
    raw[48 : 48 + core_len] = core
    # Break hardlink into objects/ before patching commit tree checkpoint in-place.
    cp_file.unlink()
    cp_file.write_bytes(bytes(raw))

    h.rreturn("purge_memory")
    h.wait(3)

    h.tp(600.5, 65.0, 600.5)
    h.command("damage @s 10 minecraft:generic")
    for _ in range(10):
        p_moved = h.state()["player"]
        if p_moved["health"] <= hp_saved - 5.0:
            break
        h.wait(2)

    assert abs(p_moved["position"][0] - 600.5) < 2.0, "Player did not move"
    assert p_moved["health"] < hp_saved, f"Player did not take damage: {p_moved['health']}"

    h.rreturn("load")
    h.wait(8)

    p_after = h.state()["player"]
    pos_x = p_after["position"][0]
    pos_z = p_after["position"][2]
    assert abs(pos_x - 500.5) < 2.0 and abs(pos_z - 500.5) < 2.0, (
        f"Player position not restored from disk fallback: pos={p_after['position']}"
    )
    assert abs(p_after["health"] - hp_saved) < 1.0, (
        f"Player health not restored from disk fallback: health={p_after['health']} vs saved={hp_saved}"
    )
    h.tp(0.5, 65.0, 0.5)
    h.wait(4)


def test_124_disk_checkpoint_reopen_entity_type_client_sync(h):
    """F7 after world reopen must clear stale LAN entity tracker state so colliding IDs do not render old species on the client."""
    orig_world = h.world
    w_ent = f"rreturn_e2e_ent_kind_{int(time.time())}"

    try:
        h.open_world(w_ent, seed=12345, mode="creative")
        h.command("gamerule spawn_mobs false")
        h.command("difficulty hard")
        h.tp(0.5, 65.0, -3.0)
        h.command("fill -6 64 -6 10 64 10 minecraft:stone")
        h.command("fill -6 65 -6 10 72 10 minecraft:air")
        h.command("kill @e[type=!player]")
        h.command("kill @e[type=!player]")
        h.wait(4)
        assert h.exit_to_title(timeout=30), "Failed initial clean reopen setup"
        h.open_world(w_ent, seed=12345, mode="creative")
        h.wait(6)

        def _client_nearby_mobs():
            return [
                e for e in h.entities(12).get("entities", [])
                if e.get("kind") == "mob"
            ]

        for i in range(3):
            h.command(f"summon minecraft:sheep {1.5 + i} 65.0 2.5 {{NoAI:1b,Tags:['t124_saved']}}")
        h.command("summon minecraft:pig 4.5 65.0 2.5 {NoAI:1b,Tags:['t124_saved']}")
        h.wait(8)

        saved_mobs = _client_nearby_mobs()
        near_types = [e.get("type") for e in saved_mobs]
        assert near_types.count("minecraft:sheep") == 3 and near_types.count("minecraft:pig") == 1, (
            f"Client did not receive initial sheep+pig: {saved_mobs}"
        )
        saved_ids = {int(e["id"]) for e in saved_mobs if e.get("type") in ("minecraft:sheep", "minecraft:pig")}
        max_saved_id = max(saved_ids)

        h.rreturn("set")
        h.wait(4)
        h.rreturn("load")
        for _ in range(12):
            h.wait(2)
            if len(_client_nearby_mobs()) >= 4:
                break
        same_types = [e.get("type") for e in _client_nearby_mobs()]
        assert same_types.count("minecraft:sheep") == 3 and same_types.count("minecraft:pig") == 1, (
            f"Same-session F7 broke sheep+pig on client: {same_types}"
        )

        h.command("kill @e[type=!player]")
        h.command("kill @e[type=!player]")
        h.wait(4)
        spawn_count = max_saved_id + 4
        for i in range(spawn_count):
            kind = "minecraft:chicken" if (i % 2 == 0) else "minecraft:zombie"
            x = 1.5 + (i % 6)
            z = 2.5 + ((i // 6) % 5)
            h.command(f"summon {kind} {x} 65.0 {z} {{NoAI:1b,Tags:['t124_other']}}")
        h.wait(8)

        rep_mobs = _client_nearby_mobs()
        rep_types = [e.get("type") for e in rep_mobs]
        assert rep_types.count("minecraft:chicken") >= 1 and rep_types.count("minecraft:zombie") >= 1, (
            f"Client did not receive replacement chicken+zombie: {rep_mobs}"
        )

        assert h.exit_to_title(timeout=30), "Failed to exit world to title"
        h.open_world(w_ent, seed=12345, mode="creative")
        h.wait(8)

        reopen_mobs = _client_nearby_mobs()
        reopen_ids = {int(e["id"]) for e in reopen_mobs}
        overlap_ids = saved_ids & reopen_ids
        assert overlap_ids == saved_ids, (
            f"Test setup failed to force full ID collision! saved_ids={sorted(saved_ids)}, reopen_ids={sorted(reopen_ids)}"
        )

        h.rreturn("load")
        h.wait(10)

        assert h.has_entity("@e[type=minecraft:sheep,tag=t124_saved]"), "Server missing restored sheep"
        assert h.has_entity("@e[type=minecraft:pig,tag=t124_saved]"), "Server missing restored pig"

        client_mobs = _client_nearby_mobs()
        client_types = [e.get("type") for e in client_mobs]
        client_remote = h.status().get("server", {}).get("entities", {})
        assert client_types.count("minecraft:sheep") == 3 and client_types.count("minecraft:pig") == 1, (
            f"Client rendered wrong species after reopen F7! saved_mobs={saved_mobs}, reopen_mobs={reopen_mobs}, after_mobs={client_mobs}, remote={client_remote}"
        )
        assert client_types.count("minecraft:chicken") == 0 and client_types.count("minecraft:zombie") == 0, (
            f"Client kept chicken/zombie species after reopen F7! saved_mobs={saved_mobs}, reopen_mobs={reopen_mobs}, after_mobs={client_mobs}, remote={client_remote}"
        )

        h.command("kill @e[type=!player]")
        h.command("summon minecraft:chicken 1.5 65.0 2.5 {NoAI:1b,Tags:['t124_purge_chk']}")
        h.command("summon minecraft:zombie 4.5 65.0 2.5 {NoAI:1b,Tags:['t124_purge_chk']}")
        h.wait(6)
        h.rreturn("purge_memory")
        h.rreturn("load")
        h.wait(10)
        purge_types = [e.get("type") for e in _client_nearby_mobs()]
        assert purge_types.count("minecraft:sheep") == 3 and purge_types.count("minecraft:pig") == 1, (
            f"Client rendered wrong species after purge_memory + F7: {purge_types}"
        )
        assert purge_types.count("minecraft:chicken") == 0 and purge_types.count("minecraft:zombie") == 0, (
            f"Client kept chicken/zombie after purge_memory + F7: {purge_types}"
        )
    finally:
        h.exit_to_title(timeout=30)
        try:
            h.raw_send(f"world-delete {w_ent} --confirm")
        except Exception:
            pass
        world_dir = default_saves_dir(h.instance) / w_ent
        if world_dir.is_dir():
            shutil.rmtree(world_dir, ignore_errors=True)
        if orig_world and orig_world != w_ent:
            h.open_world(orig_world, seed=12345)


def test_155_fast_cow_hot_rollback_and_rrch_cold_load(h):
    """Verify CoW hot F6/F7 path, nanosecond telemetry, bench run microbench cleanup, and chunks_fast.rrch cold load."""
    setup_clean_env(h)
    slot = "cow_fast_155"

    h.tp(1800.5, 65.0, 1800.5)
    h.command("fill 1796 64 1796 1804 64 1804 minecraft:stone")
    h.command("fill 1796 65 1796 1804 70 1804 minecraft:air")
    h.command("kill @e[type=!player,distance=..64]")
    h.wait(8)

    for _ in range(20):
        st = h.rreturn("status --json")
        if isinstance(st, dict) and not st.get("streaming_busy", False):
            break
        h.wait(2)

    h.command("summon minecraft:cow 1801.5 65.0 1801.5 {NoAI:1b,Tags:['t155_saved']}")
    h.command(
        "setblock 1800 65 1801 minecraft:chest"
        "{Items:[{Slot:0b,id:'minecraft:emerald',count:12}]}"
    )
    h.command("setblock 1802 65 1801 minecraft:redstone_block")
    h.wait(4)
    h.command("tick freeze")

    expected_digest = h.rreturn("status --json").get("server_entities_digest")
    assert expected_digest, "Missing server_entities_digest before checkpoint"

    h.rreturn(f"save {slot}")
    h.command("tick unfreeze")
    h.wait(2)

    # Mutate world after hot F6
    h.command("kill @e[tag=t155_saved]")
    h.command("summon minecraft:zombie 1801.5 65.0 1801.5 {NoAI:1b,Tags:['t155_future']}")
    h.command("fill 1799 65 1799 1803 67 1803 minecraft:gold_block")
    h.wait(4)
    assert not h.has_entity("@e[tag=t155_saved]"), "Test setup failed to kill saved cow"
    assert "gold_block" in h.block(1800, 65, 1801).get("block", ""), "Chest was not overwritten"

    # 1. Hot RAM rollback (is_hot_ram == True, nanosecond telemetry populated)
    h.rreturn(f"load {slot}")
    h.command("tick freeze")
    restored_digest = h.rreturn("status --json").get("server_entities_digest")
    h.command("tick unfreeze")
    h.wait(4)

    assert h.has_entity("@e[tag=t155_saved]"), "Hot F7 did not restore cow"
    assert not h.has_entity("@e[tag=t155_future]"), "Hot F7 left future zombie"
    assert "chest" in h.block(1800, 65, 1801).get("block", ""), "Hot F7 did not restore chest"
    assert "redstone_block" in h.block(1802, 65, 1801).get("block", ""), "Hot F7 did not restore redstone_block"
    chest_nbt = str(h.command("data get block 1800 65 1801"))
    assert "emerald" in chest_nbt and "12" in chest_nbt, f"Chest contents corrupted on hot F7: {chest_nbt}"
    assert restored_digest == expected_digest, f"Entity digest mismatch: {restored_digest} != {expected_digest}"

    bj = h.rreturn("bench --json")
    assert isinstance(bj, dict), f"bench --json returned non-dict: {bj}"
    rb = bj.get("last_benchmark") or {}
    sb = bj.get("last_save_benchmark") or {}
    cli = bj.get("last_client_rollback_benchmark") or {}
    se2e = bj.get("last_save_e2e_benchmark") or {}
    le2e = bj.get("last_load_e2e_benchmark") or {}
    assert rb.get("is_hot_ram") is True, f"Expected hot RAM path, got: {rb}"
    assert rb.get("total_ns", 0) > 0, f"Expected positive server F7 ns: {rb}"
    assert sb.get("total_ns", 0) > 0, f"Expected positive server F6 ns: {sb}"
    assert cli.get("total_ns", 0) > 0, f"Expected positive client F7 ns: {cli}"
    assert se2e.get("total_ns", 0) > 0 and le2e.get("total_ns", 0) > 0, (
        f"Expected positive E2E ns: save={se2e}, load={le2e}"
    )

    # 2. Ensure background disk persist completed & wrote chunks_fast.rrch + checkpoint.rrsn, then test cold load
    bl_info = h.rreturn("branch list")
    branch_map = {b["name"]: b for b in bl_info.get("branches", [])}
    assert slot in branch_map and branch_map[slot].get("tip_commit"), (
        f"Branch {slot} missing or has no tip_commit: {bl_info}"
    )
    tip_cid = branch_map[slot]["tip_commit"]

    slot_dir = default_saves_dir(h.instance) / h.world / "rreturn" / "commits" / tip_cid / "tree"
    assert (slot_dir / "chunks_fast.rrch").is_file(), f"Missing chunks_fast.rrch in {slot_dir}"
    assert (slot_dir / "checkpoint.rrsn").is_file(), f"Missing checkpoint.rrsn in {slot_dir}"

    h.command("kill @e[tag=t155_saved]")
    h.command("fill 1799 65 1799 1803 67 1803 minecraft:air")
    h.wait(4)
    h.rreturn("purge_memory")
    h.rreturn(f"load {slot}")
    h.wait(6)

    assert h.has_entity("@e[tag=t155_saved]"), "Cold rrch load did not restore cow"
    assert "chest" in h.block(1800, 65, 1801).get("block", ""), "Cold rrch load did not restore chest"
    assert "redstone_block" in h.block(1802, 65, 1801).get("block", ""), "Cold rrch load did not restore block"
    cold_chest_nbt = str(h.command("data get block 1800 65 1801"))
    assert "emerald" in cold_chest_nbt, f"Chest item missing after cold rrch load: {cold_chest_nbt}"

    cold_bj = h.rreturn("bench --json").get("last_benchmark") or {}
    assert cold_bj.get("disk_restored") is True and cold_bj.get("is_hot_ram") is False, (
        f"Expected cold disk restore flags after purge_memory: {cold_bj}"
    )

    # 2b. Repeat rollback to the SAME commit must NOT stay stuck in [COLD DISK] or rescan all chunks
    for _ in range(25):
        st_w2 = h.rreturn("status --json")
        if isinstance(st_w2, dict) and not st_w2.get("streaming_busy", False):
            break
        h.wait(2)
    h.command("setblock 1802 65 1801 minecraft:gold_block")
    h.wait(2)
    h.rreturn(f"load {slot}")
    h.wait(4)
    repeat_all = h.rreturn("bench --json") or {}
    repeat_bj = repeat_all.get("last_benchmark") or {}
    assert repeat_bj.get("is_hot_ram") is True and repeat_bj.get("disk_restored") is False, (
        f"Repeated rollback stayed stuck in COLD DISK instead of HOT RAM: {repeat_bj}"
    )
    assert repeat_bj.get("disk_files_ns", 999) == 0, (
        f"Repeated rollback re-hashed/restored disk files unnecessarily: {repeat_bj}"
    )
    assert repeat_bj.get("chunks_changed", 99999) < max(64, repeat_bj.get("chunks_total", 100) // 2), (
        f"Repeated rollback rescanned all chunks (broken Arc::ptr_eq / cursor): {repeat_bj}"
    )
    assert "redstone_block" in h.block(1802, 65, 1801).get("block", ""), (
        "Repeated hot rollback after cold load did not restore redstone_block"
    )

    # 3. Verify in-engine /rreturn bench run 10 works and cleans up __bench_tmp__
    before_block = h.block(1800, 64, 1800).get("block", "")
    micro = h.rreturn("bench run 10")
    assert isinstance(micro, dict), f"bench run 10 returned non-dict: {micro}"
    for k in ("idle_f6_ns", "idle_f7_ns", "dirty1_f6_ns", "dirty1_f7_ns"):
        assert micro.get(k, {}).get("p50_ns", 0) > 0, f"Invalid microbench stats for {k}: {micro}"
    after_block = h.block(1800, 64, 1800).get("block", "")
    assert after_block == before_block, f"Microbench modified ground block: {before_block} -> {after_block}"

    slots_after = [b.get("name") for b in h.rreturn("branch list").get("branches", [])]
    assert "__bench_tmp__" not in slots_after, f"Temporary bench slot leaked: {slots_after}"

    # 4. Verify non-blocking F7/F8 hotkeys (hot delta cursor + cold disk reload)
    for _ in range(25):
        st_w = h.rreturn("status --json")
        if isinstance(st_w, dict) and not st_w.get("streaming_busy", False):
            break
        h.wait(2)
    prev_hk_st = h.rreturn("status --json")
    prev_hk_head = prev_hk_st.get("head_commit") if isinstance(prev_hk_st, dict) else None
    prev_hk_se2e = prev_hk_st.get("last_save_e2e_benchmark") if isinstance(prev_hk_st, dict) else None
    h.command("setblock 1802 65 1801 minecraft:emerald_block")
    h.wait(2)
    h.raw_send("key key.keyboard.f7 tap")
    hk_save = None
    for _ in range(15):
        h.wait(1)
        st_hk = h.rreturn("status --json")
        if (
            isinstance(st_hk, dict)
            and st_hk.get("head_commit") != prev_hk_head
            and st_hk.get("last_save_e2e_benchmark") != prev_hk_se2e
            and (st_hk.get("last_save_e2e_benchmark") or {}).get("client_ns", 0) > 0
        ):
            hk_save = st_hk.get("last_save_e2e_benchmark")
            break
    assert hk_save and hk_save.get("client_ns", 0) > 0, f"Async F7 hotkey save telemetry missing: {hk_save}"

    prev_hk_le2e = h.rreturn("status --json").get("last_load_e2e_benchmark")
    h.command("setblock 1802 65 1801 minecraft:diamond_block")
    h.wait(2)
    assert "diamond_block" in h.block(1802, 65, 1801).get("block", ""), "Failed to place diamond_block before F8"

    h.raw_send("key key.keyboard.f8 tap")
    hk_bj = None
    for _ in range(15):
        h.wait(1)
        if "emerald_block" in h.block(1802, 65, 1801).get("block", ""):
            cand = h.rreturn("bench --json")
            if isinstance(cand, dict) and cand.get("last_load_e2e_benchmark") != prev_hk_le2e:
                hk_bj = cand
                break
    assert "emerald_block" in h.block(1802, 65, 1801).get("block", ""), "Async hot F8 did not restore emerald_block"
    hk_cli = (hk_bj or {}).get("last_client_rollback_benchmark") or {}
    hk_le2e = (hk_bj or {}).get("last_load_e2e_benchmark") or {}
    assert hk_cli.get("sections_dirtied", 9999) <= 16, (
        f"Expected bounded dirty sections on hot F8 CoW scan: {hk_cli}"
    )
    assert hk_cli.get("chunks_swapped", 9999) < max(96, hk_cli.get("chunks_total", 100) // 2), (
        f"Expected CoW Arc::ptr_eq skip on hot F8: {hk_cli}"
    )
    assert hk_cli.get("scan_swap_ns", 999_999_999) < 20_000_000, (
        f"Expected fast hot F8 client scan_swap_ns (<20ms): {hk_cli}"
    )
    assert hk_le2e.get("client_ns", 0) > 0, f"Expected positive client_ns on hot F8: {hk_le2e}"

    h.command("setblock 1802 65 1801 minecraft:gold_block")
    h.wait(2)
    h.rreturn("purge_memory")
    h.wait(2)
    h.raw_send("key key.keyboard.f8 tap")
    for _ in range(25):
        h.wait(1)
        if "emerald_block" in h.block(1802, 65, 1801).get("block", ""):
            break
    assert "emerald_block" in h.block(1802, 65, 1801).get("block", ""), "Async cold F8 did not restore emerald_block"

    h.rreturn("branch switch main")
    h.rreturn(f"branch delete {slot}")
    h.command("kill @e[type=!player,distance=..64]")
    h.command("fill 1796 64 1796 1804 70 1804 minecraft:air")
    h.wait(2)


def test_157_slots_ui_management_and_screenshots(h):
    """Test 157: Default Simple Slots moment cards + 16:9 screenshots, filters, Branch View toggle & CRUD."""
    setup_clean_env(h)
    scratch_dir = Path(tempfile.gettempdir()) / "rreturn_e2e_screenshots"
    scratch_dir.mkdir(parents=True, exist_ok=True)
    world_dir = default_saves_dir(h.instance) / h.world
    settings_path = world_dir / "rreturn" / "settings.json"
    orig_lang = None
    try:
        lang_res = h.raw_send("options-get lang")
        if isinstance(lang_res, dict) and lang_res.get("value"):
            orig_lang = lang_res.get("value")
    except Exception:
        orig_lang = None
    if orig_lang != "en_us":
        try:
            h.raw_send("options-set lang en_us")
            time.sleep(0.25)
        except Exception:
            pass

    def ui_bounds():
        res = h.rreturn("ui bounds")
        assert isinstance(res, dict) and "controls" in res, f"Expected UI bounds dict: {res}"
        return res

    def ui_pt(tag):
        b = ui_bounds()
        controls = b["controls"]
        if tag not in controls:
            def _wait_scroll_settle(prev_b):
                for _ in range(8):
                    time.sleep(0.06)
                    nb = ui_bounds()
                    if tag in nb["controls"]:
                        return nb
                    if abs(float(nb.get("scroll_y", 0.0)) - float(nb.get("target_scroll_y", 0.0))) < 1.5:
                        return nb
                    prev_b = nb
                return prev_b

            win = b.get("window", [40, 20, 400, 220])
            sx = int(round(win[0] + win[2] * 0.65))
            sy = int(round(win[1] + win[3] * 0.65))
            cur_b = b
            for step_idx in range(64):
                prev_target = float(cur_b.get("target_scroll_y", 0.0))
                max_scroll = float(cur_b.get("max_scroll_y", 0.0))
                cur_scroll = float(cur_b.get("scroll_y", 0.0))
                if step_idx > 0 and max_scroll > 0.5 and cur_scroll >= max_scroll - 0.5:
                    break
                h.raw_send(f"scroll-at {sx} {sy} -1")
                cur_b = _wait_scroll_settle(cur_b)
                controls = cur_b["controls"]
                if tag in controls:
                    return controls[tag]
                if max_scroll > 0.5 and float(cur_b.get("target_scroll_y", 0.0)) == prev_target and prev_target < max_scroll - 1.0:
                    h.raw_send("key down tap")
                    cur_b = _wait_scroll_settle(cur_b)
                    controls = cur_b["controls"]
                    if tag in controls:
                        return controls[tag]
            for step_idx in range(64):
                prev_target = float(cur_b.get("target_scroll_y", 0.0))
                cur_scroll = float(cur_b.get("scroll_y", 0.0))
                if step_idx > 0 and cur_scroll <= 0.5:
                    break
                h.raw_send(f"scroll-at {sx} {sy} 1")
                cur_b = _wait_scroll_settle(cur_b)
                controls = cur_b["controls"]
                if tag in controls:
                    return controls[tag]
                if float(cur_b.get("target_scroll_y", 0.0)) == prev_target and prev_target > 1.0:
                    h.raw_send("key up tap")
                    cur_b = _wait_scroll_settle(cur_b)
                    controls = cur_b["controls"]
                    if tag in controls:
                        return controls[tag]
            b = cur_b
        assert tag in controls, (
            f"Missing UI control '{tag}' in {sorted(controls.keys())} "
            f"(scroll={b.get('scroll_y')}/{b.get('max_scroll_y')}, "
            f"branch_view={b.get('slots_branch_view')}, "
            f"branches={[br.get('name') for br in b.get('branches', [])]}, "
            f"all_commits={[c.get('short_id') for c in b.get('all_commits', [])]})"
        )
        return controls[tag]

    def wait_thumb_file(commit_id, timeout_sec=5.0):
        thumb_path = world_dir / "rreturn" / "commits" / commit_id / "thumb.png"
        deadline = time.perf_counter() + timeout_sec
        while time.perf_counter() < deadline:
            if thumb_path.is_file() and thumb_path.stat().st_size > 128:
                raw = thumb_path.read_bytes()
                if len(raw) >= 24 and raw[:8] == b"\x89PNG\r\n\x1a\n" and raw[12:16] == b"IHDR":
                    w, hh = struct.unpack(">II", raw[16:24])
                    assert (w, hh) == (240, 135), f"Unexpected thumb dimensions {(w, hh)} for {commit_id}"
                    return thumb_path, raw
            time.sleep(0.08)
        assert False, f"Thumbnail file not generated at {thumb_path}"

    def open_slots_tab():
        if h.screen().get("screen") != "mod":
            h.raw_send("key m tap")
            time.sleep(0.2)
        assert h.screen().get("screen") == "mod", f"Expected mod screen on M: {h.screen()}"
        if ui_bounds().get("active_tab") != "slots":
            sx, sy = ui_pt("tab.slots")
            h.raw_send(f"click-at {sx} {sy}")
            time.sleep(0.2)
        assert ui_bounds().get("active_tab") == "slots"

    try:
        # Prepare a bright, recognizable 3D scene directly in front of the player.
        h.command("time set 6000")
        h.command("weather clear")
        h.tp(10.5, 70.0, 10.5)
        h.raw_send("look 0 5")
        h.command("fill 7 69 7 14 69 16 minecraft:stone_bricks")
        h.command("fill 7 70 7 14 74 16 minecraft:air")
        h.command("setblock 10 70 12 minecraft:diamond_block")
        h.command("setblock 9 70 13 minecraft:emerald_block")
        h.command("setblock 11 70 13 minecraft:gold_block")
        h.command("setblock 10 71 13 minecraft:lapis_block")
        h.command("setblock 8 70 14 minecraft:redstone_block")
        h.command("setblock 12 70 14 minecraft:oak_planks")
        h.command("clear @s")
        h.command("give @s minecraft:emerald 5")
        h.wait(6)

        # === PART 1: Default Simple Slots mode (moments feed + 16:9 screenshots) ===
        open_slots_tab()
        b0 = ui_bounds()
        assert b0.get("slots_branch_view") is False, f"Simple Slots view must be the default: {b0}"
        assert b0.get("slot_filter") == "all", b0
        for req in (
            "slot.refresh",
            "slot.input",
            "slot.save_moment",
            "slots.filter.all",
            "slots.filter.manual",
            "slots.filter.autosave",
        ):
            assert req in b0["controls"], f"Missing simple slots control '{req}' in {sorted(b0['controls'].keys())}"
        for hidden in ("branch.create", "slots.mode.simple", "slots.mode.branches"):
            assert hidden not in b0["controls"], f"Control '{hidden}' must not be shown in Slots tab"

        # Save moment #1 ("Before Boss") from UI and verify fast save + 240x135 PNG thumbnail.
        ix, iy = ui_pt("slot.input")
        h.raw_send(f"click-at {ix} {iy}")
        h.wait(2)
        h.raw_send("type Before Boss")
        h.wait(2)
        smx, smy = ui_pt("slot.save_moment")
        t_save_0 = time.perf_counter()
        h.raw_send(f"click-at {smx} {smy}")
        h.wait(4)
        save_wall_ms = (time.perf_counter() - t_save_0) * 1000.0
        st_save = h.rreturn("status --json")
        save_bench = st_save.get("last_save_benchmark") or {}
        assert save_bench.get("total_ms", 9999.0) < 250.0, f"Simple Slots save blocked server too long: {save_bench}"
        assert save_wall_ms < 2500.0, f"Simple Slots save stalled wall clock: {save_wall_ms:.1f} ms"

        b_after_boss = ui_bounds()
        assert b_after_boss.get("slot_input") == "", f"Slot input did not reset after save: {b_after_boss}"
        boss_entry = next((c for c in b_after_boss.get("all_commits", []) if c.get("message") == "Before Boss"), None)
        assert boss_entry is not None, f"'Before Boss' moment missing from all_commits: {b_after_boss.get('all_commits')}"
        cid_boss = boss_entry["id"]
        short_boss = boss_entry["short_id"]

        boss_thumb_path, boss_thumb_bytes = wait_thumb_file(cid_boss)
        assert len(boss_thumb_bytes) > 1000, f"Thumbnail PNG suspiciously small ({len(boss_thumb_bytes)} B)"
        shutil.copy2(boss_thumb_path, scratch_dir / "moment_thumb_boss.png")

        # Refresh and confirm has_thumb is true in UI snapshot.
        rx, ry = ui_pt("slot.refresh")
        h.raw_send(f"click-at {rx} {ry}")
        h.wait(3)
        boss_refreshed = next(c for c in ui_bounds()["all_commits"] if c["id"] == cid_boss)
        assert boss_refreshed.get("has_thumb") is True, f"has_thumb not reported after refresh: {boss_refreshed}"

        # Change the scene & inventory, save moment #2 ("After Loot") from UI.
        h.raw_send("key esc tap")
        time.sleep(0.15)
        assert h.screen().get("screen") == "playing", h.screen()
        h.command("setblock 10 70 12 minecraft:cobblestone")
        h.command("setblock 9 70 13 minecraft:red_wool")
        h.command("setblock 11 70 13 minecraft:yellow_wool")
        h.command("setblock 10 71 13 minecraft:orange_wool")
        h.command("clear @s")
        h.wait(4)

        open_slots_tab()
        ix, iy = ui_pt("slot.input")
        h.raw_send(f"click-at {ix} {iy}")
        h.wait(2)
        h.raw_send("type After Loot")
        h.wait(2)
        smx, smy = ui_pt("slot.save_moment")
        h.raw_send(f"click-at {smx} {smy}")
        h.wait(4)
        loot_entry = next((c for c in ui_bounds().get("all_commits", []) if c.get("message") == "After Loot"), None)
        assert loot_entry is not None, f"'After Loot' moment missing: {ui_bounds().get('all_commits')}"
        cid_loot = loot_entry["id"]
        short_loot = loot_entry["short_id"]
        wait_thumb_file(cid_loot)

        # Trigger one autosave so the Autosaves filter has a real autosave card with thumbnail.
        h.raw_send("key esc tap")
        time.sleep(0.15)
        h.command("effect clear @s")
        for _ in range(8):
            p = h.state().get("player", {})
            if p.get("health", 0) >= 19.5 and p.get("on_ground", False):
                break
            h.command("effect give @s minecraft:instant_health 1 10 true")
            h.wait(2)
        h.command("effect clear @s")
        h.rreturn("branch delete autosave")
        h.rreturn("autosave on 300")
        auto_cid = None
        for _ in range(12):
            bl = {b["name"]: b for b in h.rreturn("branch list").get("branches", [])}
            if "autosave" in bl and bl["autosave"].get("tip_commit"):
                auto_cid = bl["autosave"]["tip_commit"]
                break
            h.wait(4)
        h.rreturn("autosave off")
        assert auto_cid is not None, "Autosave commit was not created for filter test"
        wait_thumb_file(auto_cid)

        # Reopen Simple Slots tab and let textures upload, then verify filters & capture EN/RU screenshots.
        open_slots_tab()
        h.wait(6)
        time.sleep(0.25)

        b_all = ui_bounds()
        auto_entry = next((c for c in b_all["all_commits"] if c["id"] == auto_cid), None)
        assert auto_entry is not None and auto_entry.get("is_autosave") is True, b_all["all_commits"]
        short_auto = auto_entry["short_id"]

        h.raw_send(f"screenshot {scratch_dir / 'slots_simple_en.png'}")
        time.sleep(0.15)
        try:
            h.raw_send("options-set lang ru_ru")
            time.sleep(0.35)
            h.raw_send(f"screenshot {scratch_dir / 'slots_simple_ru.png'}")
            time.sleep(0.15)
            # Also capture System tab in RU to verify the new 'Режим веток' toggle visually.
            sys_x, sys_y = ui_pt("tab.system")
            h.raw_send(f"click-at {sys_x} {sys_y}")
            time.sleep(0.2)
            assert "opt.slots_branch_view" in ui_bounds()["controls"], ui_bounds()["controls"]
            h.raw_send(f"screenshot {scratch_dir / 'system_tab_ru.png'}")
            time.sleep(0.15)
            sx, sy = ui_pt("tab.slots")
            h.raw_send(f"click-at {sx} {sy}")
            time.sleep(0.2)
        finally:
            try:
                h.raw_send("options-set lang en_us")
                h.wait(6)
                time.sleep(0.35)
            except Exception:
                pass

        # Filter: Manual hides autosave, keeps manual moments.
        fmx, fmy = ui_pt("slots.filter.manual")
        h.raw_send(f"click-at {fmx} {fmy}")
        h.wait(2)
        b_man = ui_bounds()
        assert b_man.get("slot_filter") == "manual", b_man
        assert f"slot.load.{short_auto}" not in b_man["controls"], "Autosave card should be hidden under Manual filter"
        ui_pt(f"slot.load.{short_boss}")

        # Filter: Autosave shows autosave, hides manual moments.
        fax, fay = ui_pt("slots.filter.autosave")
        h.raw_send(f"click-at {fax} {fay}")
        h.wait(2)
        b_auto_f = ui_bounds()
        assert b_auto_f.get("slot_filter") == "autosave", b_auto_f
        assert f"slot.load.{short_boss}" not in b_auto_f["controls"], "Manual card should be hidden under Autosave filter"
        ui_pt(f"slot.load.{short_auto}")

        # Filter back to All.
        falx, faly = ui_pt("slots.filter.all")
        h.raw_send(f"click-at {falx} {faly}")
        h.wait(2)
        assert ui_bounds().get("slot_filter") == "all"

        # Rename moment #2 ("After Loot" -> "Treasure Room") via UI.
        rmx, rmy = ui_pt(f"slot.rename.{short_loot}")
        h.raw_send(f"click-at {rmx} {rmy}")
        h.wait(2)
        assert ui_bounds().get("renaming_commit") == cid_loot, ui_bounds()
        cx, cy = ui_pt("slot.input_clear")
        h.raw_send(f"click-at {cx} {cy}")
        h.wait(1)
        h.raw_send("type Treasure Room")
        h.wait(2)
        apx, apy = ui_pt("slot.rename_apply")
        h.raw_send(f"click-at {apx} {apy}")
        h.wait(3)
        renamed_loot = next(c for c in ui_bounds()["all_commits"] if c["id"] == cid_loot)
        assert renamed_loot.get("message") == "Treasure Room", renamed_loot

        # Load moment #1 ("Before Boss") -> UI must close & diamond_block + 5 emeralds must rewind.
        ldx, ldy = ui_pt(f"slot.load.{short_boss}")
        t_load_0 = time.perf_counter()
        h.raw_send(f"click-at {ldx} {ldy}")
        h.wait(6)
        load_wall_ms = (time.perf_counter() - t_load_0) * 1000.0
        assert h.screen().get("screen") == "playing", f"Expected UI close on moment load: {h.screen()}"
        load_bench = h.rreturn("status --json").get("last_benchmark") or {}
        assert load_bench.get("flush_save_ns", 999_999_999) < 100_000_000, load_bench
        assert load_wall_ms < 2500.0, f"Simple Slots load stalled wall clock: {load_wall_ms:.1f} ms"
        assert "diamond_block" in h.block(10, 70, 12).get("block", ""), h.block(10, 70, 12)
        assert h.inventory().get("counts", {}).get("minecraft:emerald") == 5, h.inventory()

        # Delete moment #2 ("Treasure Room") via 2-click confirmation & verify thumb.png is cleaned up.
        open_slots_tab()
        dlx, dly = ui_pt(f"slot.delete.{short_loot}")
        h.raw_send(f"click-at {dlx} {dly}")
        time.sleep(0.15)
        assert any(c["id"] == cid_loot for c in ui_bounds()["all_commits"]), (
            "Single click deleted moment without confirmation!"
        )
        dlx2, dly2 = ui_pt(f"slot.delete.{short_loot}")
        h.raw_send(f"click-at {dlx2} {dly2}")
        h.wait(4)
        assert not any(c["id"] == cid_loot for c in ui_bounds()["all_commits"]), (
            "Moment still listed after confirmed delete"
        )
        loot_thumb = world_dir / "rreturn" / "commits" / cid_loot / "thumb.png"
        assert not loot_thumb.exists(), f"Deleted moment thumb.png still on disk: {loot_thumb}"

        # === PART 2: Enable Branch View via System tab toggle & verify persistence + full Git CRUD ===
        sys_x, sys_y = ui_pt("tab.system")
        h.raw_send(f"click-at {sys_x} {sys_y}")
        h.wait(2)
        bvt_x, bvt_y = ui_pt("opt.slots_branch_view")
        h.raw_send(f"click-at {bvt_x} {bvt_y}")
        h.wait(2)
        sx, sy = ui_pt("tab.slots")
        h.raw_send(f"click-at {sx} {sy}")
        h.wait(3)
        b_br = ui_bounds()
        assert b_br.get("slots_branch_view") is True, f"Branch View did not activate: {b_br}"
        assert "slots.mode.simple" not in b_br["controls"] and "slots.mode.branches" not in b_br["controls"], b_br["controls"]
        assert "slot.input" in b_br["controls"] and "branch.commit" in b_br["controls"] and "branch.create" in b_br["controls"] and "slot.refresh" in b_br["controls"], b_br["controls"]
        assert "branch.delete.main" in b_br["controls"], "main branch must allow deletion like any git branch"
        assert settings_path.is_file(), f"Missing world settings file {settings_path}"
        saved_ui_cfg = json.loads(settings_path.read_text(encoding="utf-8"))
        assert saved_ui_cfg.get("ui", {}).get("branch_view") is True, saved_ui_cfg

        # Invalid branch name validation when creating branch & clear button.
        ix, iy = ui_pt("slot.input")
        h.raw_send(f"click-at {ix} {iy}")
        h.wait(2)
        h.raw_send("type bad branch!")
        h.wait(2)
        b_inv = ui_bounds()
        assert b_inv.get("slot_input") == "bad branch!", b_inv
        assert "slot.input_clear" in b_inv["controls"], b_inv["controls"]
        cx, cy = ui_pt("slot.input_clear")
        h.raw_send(f"click-at {cx} {cy}")
        h.wait(2)
        assert ui_bounds().get("slot_input") == "", "Expected branch input cleared"

        # Create branch 'speedrun_1' from UI (switch -c, preserves live blocks) and commit onto it.
        h.raw_send("type speedrun_1")
        h.wait(2)
        crx, cry = ui_pt("branch.create")
        h.raw_send(f"click-at {crx} {cry}")
        h.wait(3)
        st_cr = h.rreturn("status --json")
        assert st_cr.get("current_branch") == "speedrun_1", f"Expected HEAD -> speedrun_1: {st_cr}"

        cmx, cmy = ui_pt("branch.commit")
        t_ui_save_0 = time.perf_counter()
        h.raw_send(f"click-at {cmx} {cmy}")
        h.wait(4)
        ui_save_elapsed_ms = (time.perf_counter() - t_ui_save_0) * 1000.0
        st_after_ui_save = h.rreturn("status --json")
        save_bench_br = st_after_ui_save.get("last_save_benchmark") or {}
        assert save_bench_br.get("total_ms", 9999.0) < 250.0, (
            f"Branches UI commit blocked too long on server: {save_bench_br}"
        )
        assert ui_save_elapsed_ms < 2500.0, (
            f"Branches UI commit stalled wall clock: {ui_save_elapsed_ms:.1f} ms"
        )
        b1 = ui_bounds()
        assert b1.get("slot_input") == "", f"Branch input did not reset after commit: {b1}"
        branch_names_1 = [b["name"] for b in b1.get("branches", [])]
        assert "speedrun_1" in branch_names_1, f"speedrun_1 missing in UI branches: {b1}"
        sr1 = next(b for b in b1["branches"] if b["name"] == "speedrun_1")
        assert sr1["is_active"] is True and sr1["tip_commit"], sr1
        assert st_after_ui_save.get("current_branch") == "speedrun_1"
        wait_thumb_file(sr1["tip_commit"])

        # Modify world & items, create 'speedrun_2' via UI & commit.
        h.raw_send("key esc tap")
        time.sleep(0.15)
        assert h.screen().get("screen") == "playing", h.screen()
        h.command("setblock 10 70 12 minecraft:cobblestone")
        h.command("clear @s")
        h.wait(3)

        open_slots_tab()
        ix, iy = ui_pt("slot.input")
        h.raw_send(f"click-at {ix} {iy}")
        h.wait(2)
        h.raw_send("type speedrun_2")
        h.wait(2)
        crx, cry = ui_pt("branch.create")
        h.raw_send(f"click-at {crx} {cry}")
        h.wait(3)
        cmx, cmy = ui_pt("branch.commit")
        h.raw_send(f"click-at {cmx} {cmy}")
        h.wait(4)

        b_both = ui_bounds()
        both_names = [b["name"] for b in b_both.get("branches", [])]
        assert "speedrun_1" in both_names and "speedrun_2" in both_names, b_both
        sr2 = next(b for b in b_both["branches"] if b["name"] == "speedrun_2")
        wait_thumb_file(sr2["tip_commit"])
        h.wait(4)
        h.raw_send(f"screenshot {scratch_dir / 'branches_ui_en.png'}")
        time.sleep(0.15)

        # Verify Russian locale rendering of Branch View & expanded commit thumbnails at 1280x720.
        try:
            h.raw_send("options-set lang ru_ru")
            time.sleep(0.35)
            h.raw_send(f"screenshot {scratch_dir / 'branches_ui_ru.png'}")
            time.sleep(0.15)
            # Scroll down to the expanded commit history to inspect 48x27 commit thumbnails too.
            ui_pt(f"commit.checkout.{sr2['tip_commit']}")
            time.sleep(0.15)
            h.raw_send(f"screenshot {scratch_dir / 'branches_history_ru.png'}")
            time.sleep(0.15)
        finally:
            try:
                h.raw_send("options-set lang en_us")
                h.wait(6)
                time.sleep(0.35)
            except Exception:
                pass

        # Switch to 'speedrun_1' from UI -> settings must close & world/inventory must rewind.
        lx, ly = ui_pt("branch.switch.speedrun_1")
        t_ui_load_0 = time.perf_counter()
        h.raw_send(f"click-at {lx} {ly}")
        h.wait(6)
        ui_load_elapsed_ms = (time.perf_counter() - t_ui_load_0) * 1000.0
        assert h.screen().get("screen") == "playing", (
            f"Expected UI to close cleanly on branch switch, got: {h.screen()}"
        )
        load_bench_br = h.rreturn("status --json").get("last_benchmark") or {}
        assert load_bench_br.get("flush_save_ns", 999_999_999) < 100_000_000, (
            f"Branches UI switch stalled waiting for unrelated disk flush: {load_bench_br}"
        )
        assert ui_load_elapsed_ms < 2500.0, (
            f"Branches UI switch stalled wall clock: {ui_load_elapsed_ms:.1f} ms"
        )
        assert "diamond_block" in h.block(10, 70, 12).get("block", ""), (
            f"Block did not rewind to diamond_block via UI switch: {h.block(10, 70, 12)}"
        )
        assert h.inventory().get("counts", {}).get("minecraft:emerald") == 5, (
            f"Inventory emeralds did not rewind via UI switch: {h.inventory()}"
        )
        assert h.rreturn("status --json").get("current_branch") == "speedrun_1"

        # Reopen UI: rename 'speedrun_2' -> 'speedrun_2_ren', then double-click delete both branches.
        open_slots_tab()
        rnx, rny = ui_pt("branch.rename.speedrun_2")
        h.raw_send(f"click-at {rnx} {rny}")
        h.wait(2)
        assert ui_bounds().get("renaming_branch") == "speedrun_2", ui_bounds()
        cx, cy = ui_pt("slot.input_clear")
        h.raw_send(f"click-at {cx} {cy}")
        h.wait(1)
        h.raw_send("type speedrun_2_ren")
        h.wait(2)
        apx, apy = ui_pt("branch.rename_apply")
        h.raw_send(f"click-at {apx} {apy}")
        h.wait(3)
        ren_names = [b["name"] for b in ui_bounds().get("branches", [])]
        assert "speedrun_2_ren" in ren_names and "speedrun_2" not in ren_names, ren_names

        for target in ("speedrun_2_ren", "speedrun_1"):
            dx, dy = ui_pt(f"branch.delete.{target}")
            h.raw_send(f"click-at {dx} {dy}")
            time.sleep(0.15)
            assert any(b["name"] == target for b in ui_bounds().get("branches", [])), (
                f"Single click deleted {target} without confirmation!"
            )
            dx2, dy2 = ui_pt(f"branch.delete.{target}")
            h.raw_send(f"click-at {dx2} {dy2}")
            h.wait(4)
            assert not any(b["name"] == target for b in ui_bounds().get("branches", [])), (
                f"{target} still present in UI after confirm delete"
            )
            ref_file = world_dir / "rreturn" / "refs" / "heads" / f"{target}.ref"
            assert not ref_file.exists(), f"{target} ref file still exists on disk: {ref_file}"

        # Disable Branch View via System tab toggle and verify Simple Slots mode returns.
        sys_x, sys_y = ui_pt("tab.system")
        h.raw_send(f"click-at {sys_x} {sys_y}")
        h.wait(2)
        bvt_x, bvt_y = ui_pt("opt.slots_branch_view")
        h.raw_send(f"click-at {bvt_x} {bvt_y}")
        h.wait(2)
        sx, sy = ui_pt("tab.slots")
        h.raw_send(f"click-at {sx} {sy}")
        h.wait(2)
        b_back = ui_bounds()
        assert b_back.get("slots_branch_view") is False, f"System toggle did not disable Branch View: {b_back}"
        assert "slot.save_moment" in b_back["controls"], b_back["controls"]
        saved_ui_cfg_2 = json.loads(settings_path.read_text(encoding="utf-8"))
        assert saved_ui_cfg_2.get("ui", {}).get("branch_view") is False, saved_ui_cfg_2

        h.raw_send("key esc tap")
        time.sleep(0.15)
    finally:
        for _ in range(3):
            try:
                if h.screen().get("screen") == "mod":
                    h.raw_send("key esc tap")
                    time.sleep(0.15)
                else:
                    break
            except Exception:
                break
        if orig_lang:
            try:
                h.raw_send(f"options-set lang {orig_lang}")
            except Exception:
                pass
        h.rreturn("autosave off")
        h.rreturn("branch switch main")
        h.rreturn("branch delete speedrun_1")
        h.rreturn("branch delete speedrun_2")
        h.rreturn("branch delete speedrun_2_ren")
        h.rreturn("branch delete autosave")
        h.command("clear @s")
        h.command("fill 7 69 7 14 74 16 minecraft:air")
        h.wait(2)


def test_165_chunk_unload_disk_rollback_fast_and_exact(h):
    """Test 165: Byte-exact disk rollback after chunk unloads avoids slow SHA-256 and full terrain reparse."""
    setup_clean_env(h)
    slot = "unload_fast_165"

    def wait_streaming_idle(max_iters=35):
        for _ in range(max_iters):
            st = h.rreturn("status --json")
            if isinstance(st, dict) and not st.get("streaming_busy", False):
                return
            h.wait(2)

    try:
        # Prepare far checkpoint region B (2920, 65, 2600) so it persists to .mca on disk.
        h.tp(2920.5, 65.0, 2600.5)
        wait_streaming_idle()
        h.command("fill 2918 64 2598 2922 64 2602 minecraft:stone")
        h.command("fill 2918 65 2598 2922 69 2602 minecraft:air")
        h.command("kill @e[tag=t165_far]")
        h.command("kill @e[tag=t165_future_far]")
        h.command("setblock 2920 65 2601 minecraft:emerald_block")
        h.command("summon minecraft:cow 2921.5 65.0 2600.5 {NoAI:1b,Tags:['t165_far']}")
        h.wait(6)
        assert "emerald_block" in h.block(2920, 65, 2601).get("block", ""), "Setup failed in region B"
        assert h.has_entity("@e[tag=t165_far]"), "Setup cow missing in region B"

        # Move to home region A (2600, 65, 2600) -> region B unloads & flushes to disk before save.
        h.tp(2600.5, 65.0, 2600.5)
        wait_streaming_idle()
        h.command("fill 2598 64 2598 2602 64 2602 minecraft:stone")
        h.command("fill 2598 65 2598 2602 69 2602 minecraft:air")
        h.command("kill @e[tag=t165_home]")
        h.command("setblock 2600 65 2601 minecraft:diamond_block")
        h.command("summon minecraft:sheep 2601.5 65.0 2600.5 {NoAI:1b,Tags:['t165_home']}")
        h.wait(8)
        wait_streaming_idle()

        h.rreturn(f"save {slot}")
        h.wait(6)

        # Phase 1: Mutate far region B, then travel far away so region B unloads mutated .mca to disk.
        h.tp(2920.5, 65.0, 2600.5)
        wait_streaming_idle()
        h.command("setblock 2920 65 2601 minecraft:obsidian")
        h.command("kill @e[tag=t165_far]")
        h.command("summon minecraft:zombie 2921.5 65.0 2600.5 {NoAI:1b,Tags:['t165_future_far']}")
        h.wait(4)
        assert "obsidian" in h.block(2920, 65, 2601).get("block", ""), "Region B mutation failed"
        assert not h.has_entity("@e[tag=t165_far]"), "Region B cow kill failed"
        assert h.has_entity("@e[tag=t165_future_far]"), "Region B future zombie spawn failed"

        h.tp(3450.5, 65.0, 2600.5)
        wait_streaming_idle()
        h.wait(6)

        # Roll back to slot: must restore modified .mca cleanly and fast (reusing terrain + byte compare).
        h.rreturn(f"load {slot}")
        h.wait(6)
        bj1 = (h.rreturn("bench --json") or {}).get("last_benchmark") or {}
        assert bj1.get("disk_restored") is True, f"Expected disk restore after far chunk unloads: {bj1}"
        assert bj1.get("streaming_ns", 999_999_999) < 25_000_000, (
            f"Streaming rebuild still reparsed full terrain (>25 ms): {bj1}"
        )
        assert bj1.get("disk_files_ns", 999_999_999) < 40_000_000, (
            f"Disk file restore too slow (>40 ms): {bj1}"
        )
        assert "diamond_block" in h.block(2600, 65, 2601).get("block", ""), "Home block not restored"
        assert h.has_entity("@e[tag=t165_home]"), "Home sheep not restored"

        # Phase 2: Immediate follow-up rollback (inside 2s racy window) must stay HOT RAM with no chain unload.
        wait_streaming_idle()
        h.command("setblock 2600 65 2601 minecraft:gold_block")
        h.wait(2)
        h.rreturn(f"load {slot}")
        h.wait(4)
        bj2 = (h.rreturn("bench --json") or {}).get("last_benchmark") or {}
        assert bj2.get("is_hot_ram") is True and bj2.get("disk_restored") is False, (
            f"Follow-up rollback after disk restore fell back to COLD DISK (chain unload bug): {bj2}"
        )
        assert bj2.get("streaming_ns", 999) == 0 and bj2.get("disk_files_ns", 999) == 0, (
            f"Follow-up hot rollback should not rebuild streaming or touch disk files: {bj2}"
        )
        assert "diamond_block" in h.block(2600, 65, 2601).get("block", ""), "Follow-up rollback failed"

        # Phase 3: Verify 100% zero-loss accuracy of unloaded region B on disk!
        h.tp(2920.5, 65.0, 2600.5)
        wait_streaming_idle()
        h.wait(6)
        b_far = h.block(2920, 65, 2601)
        assert "emerald_block" in b_far.get("block", ""), (
            f"Unloaded region B .mca was not restored byte-exact (got {b_far})"
        )
        assert h.has_entity("@e[tag=t165_far]"), "Unloaded region B saved cow missing after disk rollback"
        assert not h.has_entity("@e[tag=t165_future_far]"), (
            "Unloaded region B future zombie leaked after disk rollback"
        )
    finally:
        h.rreturn("branch switch main")
        h.rreturn(f"branch delete {slot}")
        h.tp(2920.5, 65.0, 2600.5)
        h.wait(4)
        h.command("kill @e[tag=t165_far]")
        h.command("kill @e[tag=t165_future_far]")
        h.command("fill 2918 64 2598 2922 69 2602 minecraft:air")
        h.tp(2600.5, 65.0, 2600.5)
        h.wait(4)
        h.command("kill @e[tag=t165_home]")
        h.command("fill 2598 64 2598 2602 69 2602 minecraft:air")
        h.tp(0.5, 65.0, 0.5)
        h.wait(2)


