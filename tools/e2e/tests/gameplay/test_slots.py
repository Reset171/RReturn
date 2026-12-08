"""Test 11: Timeline branching with named slots."""

import os
import shutil
import tempfile
import time
from pathlib import Path
from tools.e2e.rreturn_harness import default_saves_dir
from .. import setup_clean_env


def test_11_slots_branching(h):
    setup_clean_env(h)

    h.tp(50.5, 75.0, 50.5)
    h.wait(8)
    h.rreturn("save slot_alpha")
    h.wait(4)

    h.tp(0.5, 75.0, 0.5)
    h.wait(8)
    h.rreturn("save slot_beta")
    h.wait(4)

    slots = h.rreturn("slots")
    slot_names = [s["slot"] for s in slots.get("slots", [])]
    assert "slot_alpha" in slot_names, f"slot_alpha missing from slots: {slots}"
    assert "slot_beta" in slot_names, f"slot_beta missing from slots: {slots}"

    h.rreturn("load slot_alpha")
    h.wait(8)
    pos_a = h.state()["player"]["position"]
    assert abs(pos_a[0] - 50.5) < 1.5 and abs(pos_a[2] - 50.5) < 1.5, f"Did not rewind to alpha: {pos_a}"

    h.rreturn("load slot_beta")
    h.wait(8)
    pos_b = h.state()["player"]["position"]
    assert abs(pos_b[0] - 0.5) < 1.5 and abs(pos_b[2] - 0.5) < 1.5, f"Did not rewind to beta: {pos_b}"

    invalid_res = h.rreturn("slot save ../bad")
    assert "Invalid slot name" in str(invalid_res), f"Invalid slot name was not rejected: {invalid_res}"

    h.tp(25.5, 75.0, 25.5)
    h.wait(4)
    h.rreturn("save slot_io_guard")
    h.wait(4)
    slots_dir = default_saves_dir(h.instance) / h.world / "rreturn" / "slots"
    if slots_dir.is_dir() and hasattr(os, "geteuid") and os.geteuid() != 0:
        h.tp(60.5, 75.0, 60.5)
        h.wait(4)
        os.chmod(slots_dir, 0o555)
        try:
            io_res = h.rreturn("save slot_io_guard")
        finally:
            os.chmod(slots_dir, 0o755)
        err_text = str(io_res).lower()
        assert "failed" in err_text or "ошибка" in err_text or "i/o" in err_text, (
            f"Unwritable checkpoint save did not report I/O failure: {io_res}"
        )
        h.rreturn("load slot_io_guard")
        h.wait(6)
        pos_guard = h.state()["player"]["position"]
        assert abs(pos_guard[0] - 25.5) < 1.5 and abs(pos_guard[2] - 25.5) < 1.5, (
            f"Known-good checkpoint corrupted after I/O failure: {pos_guard}"
        )

    h.rreturn("slot delete slot_io_guard")
    h.rreturn("slot delete slot_alpha")
    h.rreturn("slot delete slot_beta")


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
    h.wait(4)
    hp_saved = h.state()["player"]["health"]
    live_uuid = h.rreturn("json")["player"]["uuid"]
    h.rreturn("set")
    h.wait(4)

    cp_file = default_saves_dir(h.instance) / h.world / "rreturn" / "checkpoint" / "checkpoint.rrsn"
    assert cp_file.is_file(), f"checkpoint.rrsn not found at {cp_file}"

    raw = bytearray(cp_file.read_bytes())
    magic, ver, _codec, _gt, _ts, _gcnt, core_len, _core_crc, _lraw, _lstored, _lcrc = struct.unpack(
        "<4sHHqQIIIIII", raw[:48]
    )
    assert magic == b"RRSN" and ver == 1, f"Invalid RRSN header: {magic!r} v{ver}"
    core = bytearray(raw[48 : 48 + core_len])
    live_bytes = bytes.fromhex(live_uuid)
    dummy_bytes = bytes.fromhex("3bfd098ae4013b628300bbcb64541035")
    assert live_bytes in core, f"Player UUID {live_uuid} not found in RRSN core section"
    core = bytearray(bytes(core).replace(live_bytes, dummy_bytes))
    new_crc = zlib.crc32(core) & 0xFFFFFFFF
    raw[32:36] = struct.pack("<I", new_crc)
    raw[48 : 48 + core_len] = core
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
    slots_info = h.rreturn("slot list")
    slot_names = [s.get("slot") for s in slots_info.get("slots", [])]
    assert slot in slot_names, f"Slot {slot} missing from slot list: {slots_info}"

    slot_dir = default_saves_dir(h.instance) / h.world / "rreturn" / "slots" / slot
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

    # 3. Verify in-engine /rreturn bench run 10 works and cleans up __bench_tmp__
    before_block = h.block(1800, 64, 1800).get("block", "")
    micro = h.rreturn("bench run 10")
    assert isinstance(micro, dict), f"bench run 10 returned non-dict: {micro}"
    for k in ("idle_f6_ns", "idle_f7_ns", "dirty1_f6_ns", "dirty1_f7_ns"):
        assert micro.get(k, {}).get("p50_ns", 0) > 0, f"Invalid microbench stats for {k}: {micro}"
    after_block = h.block(1800, 64, 1800).get("block", "")
    assert after_block == before_block, f"Microbench modified ground block: {before_block} -> {after_block}"

    slots_after = [s.get("slot") for s in h.rreturn("slot list").get("slots", [])]
    assert "__bench_tmp__" not in slots_after, f"Temporary bench slot leaked: {slots_after}"

    h.rreturn("slot select default")
    h.rreturn(f"slot delete {slot}")
    h.command("kill @e[type=!player,distance=..64]")
    h.command("fill 1796 64 1796 1804 70 1804 minecraft:air")
    h.wait(2)


def test_157_slots_ui_management_and_screenshots(h):
    """Test 157: World-mode Slots tab UI create/save/select/load/delete CRUD and EN/RU screenshots."""
    setup_clean_env(h)
    scratch_dir = Path(tempfile.gettempdir()) / "rreturn_e2e_screenshots"
    scratch_dir.mkdir(parents=True, exist_ok=True)
    orig_lang = None
    try:
        lang_res = h.raw_send("options-get lang")
        if isinstance(lang_res, dict) and lang_res.get("value"):
            orig_lang = lang_res.get("value")
    except Exception:
        orig_lang = None

    def ui_bounds():
        res = h.rreturn("ui bounds")
        assert isinstance(res, dict) and "controls" in res, f"Expected UI bounds dict: {res}"
        return res

    def ui_pt(tag):
        b = ui_bounds()
        controls = b["controls"]
        if tag not in controls:
            win = b.get("window", [40, 20, 400, 220])
            sx = int(round(win[0] + win[2] * 0.65))
            sy = int(round(win[1] + win[3] * 0.65))
            for _ in range(12):
                h.raw_send(f"scroll-at {sx} {sy} -2")
                time.sleep(0.1)
                controls = ui_bounds()["controls"]
                if tag in controls:
                    return controls[tag]
        assert tag in controls, f"Missing UI control '{tag}' in {sorted(controls.keys())}"
        return controls[tag]

    try:
        h.tp(10.5, 70.0, 10.5)
        h.command("fill 8 69 8 12 69 12 minecraft:stone")
        h.command("fill 8 70 8 12 73 12 minecraft:air")
        h.command("setblock 10 70 12 minecraft:diamond_block")
        h.command("clear @s")
        h.command("give @s minecraft:emerald 5")
        h.wait(4)

        # Open K -> navigate to Slots tab.
        h.raw_send("key k tap")
        time.sleep(0.2)
        assert h.screen().get("screen") == "mod", f"Expected mod screen on K: {h.screen()}"
        sx, sy = ui_pt("tab.slots")
        h.raw_send(f"click-at {sx} {sy}")
        time.sleep(0.2)
        b0 = ui_bounds()
        assert b0["active_tab"] == "slots", b0
        assert "slot.input" in b0["controls"] and "slot.create" in b0["controls"], b0["controls"]
        assert "slot.save.default" in b0["controls"], b0["controls"]
        assert "slot.delete.default" not in b0["controls"], "default slot must never have delete button"

        # Invalid slot name validation & clear button.
        ix, iy = ui_pt("slot.input")
        h.raw_send(f"click-at {ix} {iy}")
        h.wait(2)
        h.raw_send("type bad slot!")
        h.wait(2)
        b_inv = ui_bounds()
        assert b_inv.get("slot_input") == "bad slot!", b_inv
        assert "slot.input_clear" in b_inv["controls"], b_inv["controls"]
        cx, cy = ui_pt("slot.input_clear")
        h.raw_send(f"click-at {cx} {cy}")
        h.wait(2)
        assert ui_bounds().get("slot_input") == "", "Expected slot input cleared"

        # Create named slot 'speedrun_1' from UI.
        h.raw_send("type speedrun_1")
        h.wait(2)
        crx, cry = ui_pt("slot.create")
        t_ui_save_0 = time.perf_counter()
        h.raw_send(f"click-at {crx} {cry}")
        h.wait(4)
        ui_save_elapsed_ms = (time.perf_counter() - t_ui_save_0) * 1000.0
        st_after_ui_save = h.rreturn("status --json")
        save_bench = st_after_ui_save.get("last_save_benchmark") or {}
        assert save_bench.get("total_ms", 9999.0) < 250.0, (
            f"Slots UI save blocked too long on server: {save_bench}"
        )
        assert ui_save_elapsed_ms < 2500.0, (
            f"Slots UI save stalled wall clock: {ui_save_elapsed_ms:.1f} ms"
        )
        b1 = ui_bounds()
        assert b1.get("slot_input") == "", f"Slot input did not reset after create: {b1}"
        slot_names_1 = [s["name"] for s in b1.get("slots", [])]
        assert "speedrun_1" in slot_names_1, f"speedrun_1 missing in UI slots: {b1}"
        sr1 = next(s for s in b1["slots"] if s["name"] == "speedrun_1")
        assert sr1["is_active"] is True and sr1["exists"] is True, sr1
        assert h.rreturn("status --json").get("current_slot") == "speedrun_1"

        # Modify world & items, create 'speedrun_2' via UI.
        h.raw_send("key esc tap")
        time.sleep(0.15)
        assert h.screen().get("screen") == "playing", h.screen()
        h.command("setblock 10 70 12 minecraft:cobblestone")
        h.command("clear @s")
        h.wait(3)

        h.raw_send("key k tap")
        time.sleep(0.2)
        b2 = ui_bounds()
        if b2["active_tab"] != "slots":
            sx, sy = ui_pt("tab.slots")
            h.raw_send(f"click-at {sx} {sy}")
            time.sleep(0.2)
        ix, iy = ui_pt("slot.input")
        h.raw_send(f"click-at {ix} {iy}")
        h.wait(2)
        h.raw_send("type speedrun_2")
        h.wait(2)
        crx, cry = ui_pt("slot.create")
        h.raw_send(f"click-at {crx} {cry}")
        h.wait(4)

        b_both = ui_bounds()
        both_names = [s["name"] for s in b_both.get("slots", [])]
        assert "speedrun_1" in both_names and "speedrun_2" in both_names, b_both
        h.raw_send(f"screenshot {scratch_dir / 'slots_ui_en.png'}")
        time.sleep(0.15)

        # Verify Russian locale rendering at 1280x720 too.
        try:
            h.raw_send("options-set lang ru_ru")
            time.sleep(0.3)
            h.raw_send(f"screenshot {scratch_dir / 'slots_ui_ru.png'}")
            time.sleep(0.15)
        finally:
            if orig_lang:
                try:
                    h.raw_send(f"options-set lang {orig_lang}")
                    time.sleep(0.2)
                except Exception:
                    pass

        # Load 'speedrun_1' from UI -> settings must close & world/inventory must rewind.
        lx, ly = ui_pt("slot.load.speedrun_1")
        t_ui_load_0 = time.perf_counter()
        h.raw_send(f"click-at {lx} {ly}")
        h.wait(6)
        ui_load_elapsed_ms = (time.perf_counter() - t_ui_load_0) * 1000.0
        assert h.screen().get("screen") == "playing", (
            f"Expected UI to close cleanly on slot load, got: {h.screen()}"
        )
        load_bench = h.rreturn("status --json").get("last_benchmark") or {}
        assert load_bench.get("flush_save_ns", 999_999_999) < 100_000_000, (
            f"Slots UI load stalled waiting for unrelated disk flush: {load_bench}"
        )
        assert ui_load_elapsed_ms < 2500.0, (
            f"Slots UI load stalled wall clock: {ui_load_elapsed_ms:.1f} ms"
        )
        assert "diamond_block" in h.block(10, 70, 12).get("block", ""), (
            f"Block did not rewind to diamond_block via UI load: {h.block(10, 70, 12)}"
        )
        assert h.inventory().get("counts", {}).get("minecraft:emerald") == 5, (
            f"Inventory emeralds did not rewind via UI load: {h.inventory()}"
        )
        assert h.rreturn("status --json").get("current_slot") == "speedrun_1"

        # Reopen UI: select 'default' active, double-click delete 'speedrun_2' & 'speedrun_1'.
        h.raw_send("key k tap")
        time.sleep(0.2)
        if ui_bounds()["active_tab"] != "slots":
            sx, sy = ui_pt("tab.slots")
            h.raw_send(f"click-at {sx} {sy}")
            time.sleep(0.2)

        sel_x, sel_y = ui_pt("slot.select.default")
        h.raw_send(f"click-at {sel_x} {sel_y}")
        h.wait(3)
        assert h.rreturn("status --json").get("current_slot") == "default"

        for target in ("speedrun_2", "speedrun_1"):
            dx, dy = ui_pt(f"slot.delete.{target}")
            h.raw_send(f"click-at {dx} {dy}")
            time.sleep(0.15)
            # First click arms confirmation; slot still exists.
            assert any(s["name"] == target for s in ui_bounds().get("slots", [])), (
                f"Single click deleted {target} without confirmation!"
            )
            dx2, dy2 = ui_pt(f"slot.delete.{target}")
            h.raw_send(f"click-at {dx2} {dy2}")
            h.wait(4)
            assert not any(s["name"] == target for s in ui_bounds().get("slots", [])), (
                f"{target} still present in UI after confirm delete"
            )
            slot_dir = default_saves_dir(h.instance) / h.world / "rreturn" / "slots" / target
            assert not slot_dir.exists(), f"{target} directory still exists on disk: {slot_dir}"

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
        h.rreturn("slot select default")
        h.rreturn("slot delete speedrun_1")
        h.rreturn("slot delete speedrun_2")
        h.command("clear @s")
        h.command("fill 8 69 8 12 73 12 minecraft:air")
        h.wait(2)

