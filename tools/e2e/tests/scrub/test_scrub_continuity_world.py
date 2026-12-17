"""Scrubbing world continuity, sound channels, and multi-chunk preview restoration tests."""

import os
import re
import shutil
import tempfile
import time
from pathlib import Path
from tools.e2e.rreturn_harness import RReturnHarness, default_saves_dir, launch_game
from ..helpers import _parse_res, _parse_pos, _setup_scrub, _server_tick, _scrub_seek_to_tick, _query_gametime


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
        h.ensure_loaded(240, 64, 236, timeout_ticks=120)
        h.ensure_loaded(224, 64, 224, timeout_ticks=120)
        h.ensure_loaded(248, 64, 248, timeout_ticks=120)
        h.command("kill @e[type=!player,distance=..96]")
        # Wait full death animation (>=20 ticks) so dying wild mobs despawn on client too.
        h.wait(24)
        for _ in range(15):
            if not _client_mobs(64):
                break
            h.wait(2)
        assert not _client_mobs(64), f"Stray wild mobs near villager site: {_client_mobs(64)}"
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
        for _ in range(20):
            if len([e for e in _client_mobs(24) if e.get("type") == "minecraft:villager"]) == 3:
                break
            h.wait(2)
        h.wait(2)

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
        h.ensure_loaded(240, 64, 236, timeout_ticks=120)
        for _ in range(40):
            if len([e for e in _client_mobs(24) if e.get("type") == "minecraft:villager"]) == 3:
                break
            h.wait(2)
        h.wait(4)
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
        for _ in range(15):
            if any(e.get("type") == "minecraft:cow" for e in _client_mobs(24)):
                break
            h.wait(2)
        assert any(e.get("type") == "minecraft:cow" for e in _client_mobs(24)), (
            f"Cow not visible before kill: {_client_mobs(24)}"
        )
        h.wait(2)
        t_cow_alive = _query_gametime(h)

        h.command("kill @e[tag=t129_cow]")
        h.wait(28)
        for _ in range(10):
            if not any(e.get("type") == "minecraft:cow" for e in _client_mobs(24)):
                break
            h.wait(3)
        assert not any(e.get("type") == "minecraft:cow" for e in _client_mobs(24)), (
            f"Killed cow still on client after despawn wait: {_client_mobs(24)}"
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
