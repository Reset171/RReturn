"""UI scrub camera turn, chunk streaming gate, cross-dimension lighting, and trading tests."""

import time
from .. import setup_clean_env
from ..helpers import SCRATCH_DIR, _scrub_seek_to_tick, _ui, _tick, _ensure_creative_flight


def test_137_scrub_commit_camera_turn_and_world_load_gate(h):
    """Commit scrub must never snap camera back on immediate turn, and scrub must wait until loading finishes and mobs sync."""
    setup_clean_env(h)
    orig_world = h.world
    h.tp(0.5, 65.0, 0.5)
    h.rreturn("scrub on")

    def ang_diff(a, b):
        return abs((float(a) - float(b) + 180.0) % 360.0 - 180.0)

    try:
        h.raw_send("look 15.0 5.0")
        h.wait(12)
        h.raw_send("look 45.0 -15.0")
        h.wait(14)

        h.raw_send("key u tap")
        h.wait(2)
        assert _ui(h)["scrubbing"] is True, _ui(h)
        h.rreturn("scrub seek_ticks -16")
        h.wait(1)
        ui_preview_enter = _ui(h)
        yaw_restored_1 = ui_preview_enter["yaw"]

        h.raw_send("key enter tap")
        h.wait(1)
        ui_post_enter = _ui(h)
        assert ui_post_enter["scrubbing"] is False, ui_post_enter
        assert ui_post_enter["pointer_captured"] is True, ui_post_enter

        h.raw_send("mouse-move 420 -120")
        h.wait(1)
        h.raw_send("mouse-move 320 -90")
        h.wait(2)
        ui_turned_1 = _ui(h)
        yaw_turned_1 = ui_turned_1["yaw"]
        pitch_turned_1 = ui_turned_1["pitch"]
        assert ang_diff(yaw_turned_1, yaw_restored_1) >= 15.0, (
            f"Mouse move after Enter commit did not turn camera enough: {ui_turned_1} vs {yaw_restored_1}"
        )

        # Past the 20-tick server teleport ack timeout (`Hub::resend_teleport`)
        h.wait(32)
        ui_stable_1 = _ui(h)
        assert ang_diff(ui_stable_1["yaw"], yaw_turned_1) <= 2.5, (
            f"Camera snapped back after Enter commit! turned={yaw_turned_1:.2f}, after_32t={ui_stable_1['yaw']:.2f}, restored={yaw_restored_1:.2f}"
        )
        assert abs(ui_stable_1["pitch"] - pitch_turned_1) <= 2.5, (
            f"Camera pitch snapped back after Enter commit! turned={pitch_turned_1:.2f}, after_32t={ui_stable_1['pitch']:.2f}"
        )

        # Second check: commit by clicking HUD Apply button
        h.wait(16)
        h.raw_send("key u tap")
        h.wait(2)
        h.rreturn("scrub seek_ticks -12")
        h.wait(1)
        yaw_restored_2 = _ui(h)["yaw"]
        hud = h.rreturn("ui scrub_hud")
        ax, ay = hud["apply_center"]
        h.raw_send(f"click-at {ax:.1f} {ay:.1f}")
        h.wait(1)
        assert _ui(h)["scrubbing"] is False, _ui(h)

        h.raw_send("mouse-move -420 110")
        h.wait(1)
        h.raw_send("mouse-move -320 70")
        h.wait(2)
        ui_turned_2 = _ui(h)
        yaw_turned_2 = ui_turned_2["yaw"]
        pitch_turned_2 = ui_turned_2["pitch"]
        assert ang_diff(yaw_turned_2, yaw_restored_2) >= 15.0, (
            f"Mouse move after Apply click did not turn camera enough: {ui_turned_2} vs {yaw_restored_2}"
        )

        h.wait(32)
        ui_stable_2 = _ui(h)
        assert ang_diff(ui_stable_2["yaw"], yaw_turned_2) <= 2.5, (
            f"Camera snapped back after HUD Apply commit! turned={yaw_turned_2:.2f}, after_32t={ui_stable_2['yaw']:.2f}"
        )
        assert abs(ui_stable_2["pitch"] - pitch_turned_2) <= 2.5, (
            f"Camera pitch snapped back after HUD Apply commit! turned={pitch_turned_2:.2f}, after_32t={ui_stable_2['pitch']:.2f}"
        )

        # Part 2: Loading screen gate & zero empty pre-mob history on reopen
        load_world = f"{orig_world}_load_{h.current_test_id}"
        h.open_world(load_world, seed=12345)
        h.rreturn("dev on")
        h.rreturn("scrub off")
        h.rreturn("scrub clear")
        h.command("fill -4 64 -4 8 64 8 minecraft:stone")
        h.command("fill -4 65 -4 8 69 8 minecraft:air")
        h.command("fill 0 65 4 2 67 6 minecraft:glass")
        h.command("fill 1 65 5 1 66 5 minecraft:air")
        h.command("tp @s 0.5 65.0 0.5")
        h.ensure_loaded(0.5, 65.0, 0.5)
        h.command('summon minecraft:cow 1.5 65.0 5.5 {NoAI:1b,PersistenceRequired:1b,Tags:["rreturn_load_mob"]}')
        h.wait(6)
        assert h.has_entity("@e[tag=rreturn_load_mob]"), "Cow failed to summon on server before save"
        assert len(h.entities(32).get("entities", [])) >= 1, (
            f"Cow failed to sync within 32 blocks before save: ents32={h.entities(32)}, ui={_ui(h)}"
        )
        h.rreturn("scrub on")
        h.rreturn("scrub clear")
        h.wait(4)
        h.save()
        h.exit_to_title(timeout=30)

        # Trigger reopen without wait_ready so we can press U while loading screen is active
        h.raw_send(f"open {load_world} 12345")
        saw_loading_tap = False
        deadline = time.time() + 30.0
        while time.time() < deadline:
            scr = h.screen().get("screen")
            if scr != "playing":
                h.raw_send("key u tap")
                saw_loading_tap = True
            else:
                break
            time.sleep(0.05)

        h.raw_send("wait-for loaded --timeout 60")
        h.wait_ready(timeout=30)
        ui_right_after_load = _ui(h)
        wl_deadline = time.time() + 10.0
        while ui_right_after_load.get("world_loading") is True and time.time() < wl_deadline:
            time.sleep(0.1)
            ui_right_after_load = _ui(h)
        assert ui_right_after_load["world_loading"] is False, ui_right_after_load
        if saw_loading_tap:
            assert ui_right_after_load["scrubbing"] is False, (
                f"Pressing U during world loading screen activated scrub: {ui_right_after_load}"
            )

        h.wait(25)
        live_ents32 = h.entities(32).get("entities", [])
        assert len(live_ents32) >= 1, (
            f"Cow missing even in live state after load! has_srv={h.has_entity('@e[tag=rreturn_load_mob]')}, ents32={h.entities(32)}, ents128={h.entities(128)}"
        )
        h.raw_send("key u tap")
        h.wait(2)
        ui_open_scrub = _ui(h)
        assert ui_open_scrub["scrubbing"] is True, ui_open_scrub
        h.rreturn("scrub seek_ticks -10000")
        h.wait(2)
        ui_earliest = _ui(h)
        assert ui_earliest["mobs_count"] >= 1, (
            f"Earliest scrub frame on world open had no mobs (rewound into empty loading frame): {ui_earliest}"
        )
        ents_earliest = h.entities(32).get("entities", [])
        if not ents_earliest:
            st_fail = h.rreturn("scrub status")
            ents128_e = h.entities(128)
            ui_e = ui_earliest
            trace = []
            for step_i in range(1, 35):
                h.rreturn("scrub seek_ticks 1")
                e32 = h.entities(32).get("entities", [])
                trace.append((step_i, len(e32), _ui(h)["mobs_count"]))
                if e32:
                    break
            assert False, (
                f"Expected synced cow at earliest scrub tick after load, got none: "
                f"live32={live_ents32}, ents128_earliest={ents128_e}, scrub={st_fail}, trace={trace}, ui={ui_e}"
            )
        h.raw_send("key esc tap")
        h.wait(2)
    finally:
        try:
            if _ui(h).get("scrubbing"):
                h.rreturn("scrub cancel")
            h.rreturn("scrub off")
        except Exception:
            pass
        h.open_world(orig_world, seed=12345)


def test_138_scrub_commit_chunk_streaming_and_no_lod_holes(h):
    """Scrub commit after world creation/chunk growth must neither wipe outer chunks nor stall future chunk streaming."""
    setup_clean_env(h)
    orig_world = h.world
    fresh_world = f"{orig_world}_fresh_chunks_{h.current_test_id}"
    try:
        h.open_world(fresh_world, seed=12345, mode="creative")
        h.rreturn("dev on")
        h.command("gamemode creative")
        for _ in range(40):
            st_ready = h.rreturn("status --json")
            if isinstance(st_ready, dict) and not st_ready.get("streaming_busy", False):
                break
            h.wait(2)
        st_init = h.state()
        p0 = st_init.get("player", {}).get("position", [0.5, 80.0, 0.5])
        h.tp(p0[0], 185.0, p0[2])
        h.wait(2)
        assert h.state().get("player", {}).get("position", [0, 0, 0])[1] >= 165.0, (
            f"Initial tp above terrain failed: {h.state()}"
        )
        assert _ensure_creative_flight(h, keep_pos=(p0[0], 185.0, p0[2])), (
            f"Could not toggle creative flight before scrub on: {h.state()}"
        )
        h.rreturn("scrub on")

        # Let initial + outer chunks stream over several ticks before rewinding to start
        h.wait(45)
        chunks_before_stay = h.entities(32).get("loaded_chunks", 0)
        assert chunks_before_stay > 0, chunks_before_stay

        h.raw_send("key u tap")
        h.wait(2)
        assert _ui(h)["scrubbing"] is True, _ui(h)
        h.rreturn("scrub seek_ticks -10000")
        h.wait(2)
        h.raw_send("key enter tap")
        h.wait(3)
        assert _ui(h)["scrubbing"] is False, _ui(h)

        chunks_after_stay = h.entities(32).get("loaded_chunks", 0)
        assert chunks_after_stay >= max(81, chunks_before_stay - 4), (
            f"Scrub commit wiped outer chunks (LOD hole trigger)! before={chunks_before_stay}, after={chunks_after_stay}"
        )

        # Now fly forward across unvisited chunks and verify movement + chunk streaming work cleanly
        pos_stay = h.state().get("player", {}).get("position", p0)
        h.raw_send("look 0.0 0.0")
        assert _ensure_creative_flight(h, keep_pos=pos_stay), (
            f"Could not toggle creative flight after scrub commit: {h.state()}"
        )
        h.raw_send("key w down")
        h.wait(60)
        h.raw_send("key w up")
        h.wait(10)

        pos_stay_flew = h.state().get("player", {}).get("position", pos_stay)
        dist_stay = ((pos_stay_flew[0] - pos_stay[0]) ** 2 + (pos_stay_flew[2] - pos_stay[2]) ** 2) ** 0.5
        assert dist_stay >= 20.0, (
            f"Player blocked flying forward after fresh-world scrub commit! pos_before={pos_stay}, pos_after={pos_stay_flew}, dist={dist_stay:.2f}, state={h.state()}"
        )
        dest_blk1 = h.block(int(pos_stay_flew[0]), int(pos_stay_flew[1]), int(pos_stay_flew[2]) + 16)
        assert dest_blk1.get("loaded") is True, (
            f"Forward chunks stopped loading after scrub commit! pos={pos_stay_flew}, dest={dest_blk1}"
        )

        # Case B: teleport far away so client forgets origin chunks, then scrub all the way back
        h.command("tp @s 600.5 185.0 600.5")
        h.wait(30)
        h.raw_send("key u tap")
        h.wait(2)
        h.rreturn("scrub seek_ticks -10000")
        h.wait(2)
        h.raw_send("key enter tap")
        h.wait(3)
        assert _ui(h)["scrubbing"] is False, _ui(h)

        st_after = h.state()
        pos_after = st_after.get("player", {}).get("position", pos_stay)
        chunks_after_commit = h.entities(32).get("loaded_chunks", 0)
        assert chunks_after_commit >= 81, (
            f"Scrub commit after far tp wiped chunks around player! after={chunks_after_commit}"
        )

        h.raw_send("look 0.0 0.0")
        assert _ensure_creative_flight(h, keep_pos=pos_after), (
            f"Could not toggle creative flight after far-tp scrub commit: {h.state()}"
        )
        h.raw_send("key w down")
        h.wait(60)
        h.raw_send("key w up")
        h.wait(10)

        pos_flew = h.state().get("player", {}).get("position", pos_after)
        dist_moved = ((pos_flew[0] - pos_after[0]) ** 2 + (pos_flew[2] - pos_after[2]) ** 2) ** 0.5
        assert dist_moved >= 20.0, (
            f"Player blocked flying forward after far-tp scrub commit! pos_after={pos_after}, pos_flew={pos_flew}, dist={dist_moved:.2f}"
        )
        dest_blk2 = h.block(int(pos_flew[0]), int(pos_flew[1]), int(pos_flew[2]) + 16)
        assert dest_blk2.get("loaded") is True, (
            f"Forward chunks stopped loading after far-tp scrub commit! pos={pos_flew}, dest={dest_blk2}"
        )
    finally:
        try:
            h.raw_send("key w up")
        except Exception:
            pass
        try:
            if _ui(h).get("scrubbing"):
                h.rreturn("scrub cancel")
            h.rreturn("scrub off")
        except Exception:
            pass
        h.open_world(orig_world, seed=12345)


def test_139_scrub_nether_portal_to_overworld_lighting_and_seamless(h):
    """Cross-dimension scrub from Nether to Overworld Step 1 keeps Overworld bright lighting & seamless switch."""
    orig_world = h.world
    fresh_world = f"{orig_world}_t139"
    try:
        def _start_flying():
            return _ensure_creative_flight(h)

        h.open_world(fresh_world, seed=12345, mode="creative")
        h.rreturn("dev on")
        h.rreturn("scrub off")
        h.command("gamemode creative")
        h.command("time set noon")
        h.wait(2)

        # Teleport near portal site first so chunks load cleanly, then build and light portal
        h.tp(1400.5, 80.0, 1396.0)
        h.raw_send("look 0.0 15.0")
        for _ in range(25):
            h.wait(2)
            st_ready = h.state()
            if (
                not _ui(h).get("world_loading")
                and h.block(1400, 80, 1400).get("loaded")
                and st_ready.get("time", {}).get("time_of_day", 0) >= 6000
            ):
                break

        h.command("fill 1398 79 1395 1402 79 1401 minecraft:stone")
        h.command("fill 1398 80 1395 1402 84 1401 minecraft:air")
        h.command("fill 1399 79 1399 1401 79 1401 minecraft:obsidian")
        h.command("fill 1399 80 1400 1399 83 1400 minecraft:obsidian")
        h.command("fill 1401 80 1400 1401 83 1400 minecraft:obsidian")
        h.command("fill 1399 83 1400 1401 83 1400 minecraft:obsidian")
        h.command("setblock 1400 80 1400 minecraft:nether_portal[axis=x]")
        h.command("time set noon")
        for _ in range(15):
            h.wait(2)
            if 5900 <= h.state().get("time", {}).get("time_of_day", 0) <= 12000:
                break

        st_before_scrub = h.state()
        assert 5900 <= st_before_scrub.get("time", {}).get("time_of_day", 0) <= 12000, (
            f"time_of_day not daytime noon before scrub on: {st_before_scrub}"
        )
        h.rreturn("scrub on")
        h.wait(20)
        scrub_st_ow = h.rreturn("scrub status")

        ui_ow = _ui(h)
        st_ow = h.state()
        assert "overworld" in st_ow.get("dimension", ""), st_ow
        assert ui_ow.get("nether_lighting") is False, ui_ow
        assert ui_ow.get("sky_light") is True, ui_ow
        assert ui_ow.get("nether_shading") is False, ui_ow
        assert ui_ow.get("overworld_skybox") is True, ui_ow
        assert abs(float(ui_ow.get("ambient_light", 1.0)) - 0.0) < 1e-4, ui_ow
        assert ui_ow.get("world_min_y") == -64 and ui_ow.get("world_height") == 384, ui_ow
        assert ui_ow.get("remote_level") == "minecraft:overworld", ui_ow
        if ui_ow.get("lightmap_sky15_rgb") is not None:
            assert min(ui_ow["lightmap_sky15_rgb"]) >= 200, (
                f"Expected bright Overworld sky15 lightmap texel: {ui_ow}"
            )

        # Enter the Nether portal
        h.tp(1400.5, 80.0, 1400.0)
        in_nether = False
        for _ in range(50):
            h.wait(2)
            st = h.state()
            ui = _ui(h)
            if "the_nether" in st.get("dimension", "") and not ui.get("world_loading"):
                in_nether = True
                break
        assert in_nether, f"Failed to arrive in the Nether cleanly: state={h.state()}, ui={_ui(h)}"
        h.wait(15)

        ui_nether = _ui(h)
        assert ui_nether.get("nether_lighting") is True, ui_nether
        assert ui_nether.get("sky_light") is False, ui_nether
        assert ui_nether.get("nether_shading") is True, ui_nether
        assert ui_nether.get("overworld_skybox") is False, ui_nether
        assert ui_nether.get("remote_level") == "minecraft:the_nether", ui_nether
        assert ui_nether.get("world_min_y") == 0 and ui_nether.get("world_height") == 256, ui_nether
        if ui_nether.get("lightmap_sky15_rgb") is not None:
            assert max(ui_nether["lightmap_sky15_rgb"]) < 140, (
                f"Expected dark Nether sky15 lightmap texel: {ui_nether}"
            )

        # 1) Preview back to Step 1 (Overworld): lighting/skybox/environment MUST match Overworld, never dark Nether lighting
        h.raw_send("key u tap")
        h.wait(2)
        assert _ui(h).get("scrubbing") is True, _ui(h)
        h.rreturn("scrub seek_ticks -10000")
        h.wait(3)

        st_prev_ow = h.state()
        ui_prev_ow = _ui(h)
        assert st_prev_ow.get("dimension") == "minecraft:overworld", (
            f"Scrub preview to Step 1 did not switch dim to overworld: {st_prev_ow}"
        )
        assert ui_prev_ow.get("remote_level") == "minecraft:overworld", (
            f"Preview remote_level stuck in Nether (causes Nether dimension_type!): {ui_prev_ow}"
        )
        assert ui_prev_ow.get("nether_lighting") is False, (
            f"Overworld preview kept dark Nether cardinal lighting: {ui_prev_ow}"
        )
        assert ui_prev_ow.get("sky_light") is True, (
            f"Overworld preview kept sky_light=False: {ui_prev_ow}"
        )
        assert ui_prev_ow.get("nether_shading") is False, (
            f"Overworld preview kept streaming nether_shading=True: {ui_prev_ow}"
        )
        assert ui_prev_ow.get("overworld_skybox") is True, (
            f"Overworld preview missing overworld skybox: {ui_prev_ow}"
        )
        assert abs(float(ui_prev_ow.get("ambient_light", 1.0)) - 0.0) < 1e-4, ui_prev_ow
        assert ui_prev_ow.get("world_min_y") == -64 and ui_prev_ow.get("world_height") == 384, ui_prev_ow
        if ui_prev_ow.get("lightmap_sky15_rgb") is not None:
            assert min(ui_prev_ow["lightmap_sky15_rgb"]) >= 200, (
                f"Overworld preview kept dark Nether lightmap! sky15={ui_prev_ow['lightmap_sky15_rgb']}, "
                f"pre_time={st_before_scrub.get('time')}, scrub_st_ow={scrub_st_ow}, "
                f"ow_time={st_ow.get('time')}, prev_time={st_prev_ow.get('time')}, "
                f"scrub_st_prev={h.rreturn('scrub status')}, prev_weather={st_prev_ow.get('weather')}"
            )

        # 2) Bidirectional preview: scrub forward back into Nether, then back to Step 1, then cancel with Esc
        h.rreturn("scrub seek_ticks 10000")
        h.wait(3)
        st_prev_ne = h.state()
        ui_prev_ne = _ui(h)
        assert st_prev_ne.get("dimension") == "minecraft:the_nether", st_prev_ne
        assert ui_prev_ne.get("nether_lighting") is True, ui_prev_ne
        assert ui_prev_ne.get("world_min_y") == 0, ui_prev_ne

        h.rreturn("scrub seek_ticks -10000")
        h.wait(3)
        assert _ui(h).get("nether_lighting") is False, _ui(h)

        h.raw_send("key escape tap")
        h.wait(2)
        ui_esc = _ui(h)
        assert ui_esc.get("scrubbing") is False, ui_esc
        assert h.state().get("dimension") == "minecraft:the_nether", h.state()
        assert ui_esc.get("nether_lighting") is True, ui_esc
        assert ui_esc.get("world_min_y") == 0, ui_esc
        assert ui_esc.get("world_loading") is False, ui_esc

        # 3) Seamless commit back to Step 1 (Overworld): NO loading screen, NO loading delay, bright Overworld lighting
        h.raw_send("key u tap")
        h.wait(2)
        h.rreturn("scrub seek_ticks -10000")
        h.wait(2)

        t0 = time.monotonic()
        h.raw_send("key enter tap")
        saw_loading = False
        first_commit_dt = None
        for _tick_idx in range(10):
            h.wait(1)
            dt = time.monotonic() - t0
            st_c = h.state()
            ui_c = _ui(h)
            if first_commit_dt is None and not ui_c.get("scrubbing"):
                first_commit_dt = dt
            if ui_c.get("world_loading") or st_c.get("screen") != "playing":
                saw_loading = True
                break
        assert not saw_loading, (
            f"Cross-dim scrub commit triggered loading screen / delay! state={h.state()}, ui={_ui(h)}"
        )
        assert first_commit_dt is not None and first_commit_dt < 1.0, (
            f"Commit took too long or remained scrubbing: first_commit_dt={first_commit_dt}"
        )

        st_done = h.state()
        ui_done = _ui(h)
        assert st_done.get("dimension") == "minecraft:overworld", st_done
        assert ui_done.get("remote_level") == "minecraft:overworld", ui_done
        assert ui_done.get("nether_lighting") is False, ui_done
        assert ui_done.get("sky_light") is True, ui_done
        assert ui_done.get("nether_shading") is False, ui_done
        assert ui_done.get("overworld_skybox") is True, ui_done
        assert abs(float(ui_done.get("ambient_light", 1.0)) - 0.0) < 1e-4, ui_done
        assert ui_done.get("world_min_y") == -64 and ui_done.get("world_height") == 384, ui_done
        if ui_done.get("lightmap_sky15_rgb") is not None:
            assert min(ui_done["lightmap_sky15_rgb"]) >= 200, (
                f"Overworld after scrub commit kept dark Nether lightmap: {ui_done}"
            )
        pos_done = st_done.get("player", {}).get("position", [0, 0, 0])
        assert abs(pos_done[2] - 1396.0) < 2.0, f"Player not restored to Step 1 pos: {pos_done}"
        chunks_done = h.entities(32).get("loaded_chunks", 0)
        assert chunks_done >= 81, f"Overworld chunks missing after seamless commit: {chunks_done}"

        # 4) Verify movement works immediately and portal can be re-entered
        h.raw_send("look 180.0 0.0")
        assert _start_flying(), f"Could not toggle flight after seamless commit: {h.state()}"
        h.raw_send("key w down")
        h.wait(15)
        h.raw_send("key w up")
        h.wait(2)
        pos_flew = h.state().get("player", {}).get("position", pos_done)
        assert pos_flew[2] < pos_done[2] - 2.0, (
            f"Movement blocked after seamless cross-dim commit: before={pos_done}, after={pos_flew}"
        )

        h.tp(1400.5, 80.0, 1400.0)
        reentered = False
        for _ in range(50):
            h.wait(2)
            st_re = h.state()
            if "the_nether" in st_re.get("dimension", "") and not _ui(h).get("world_loading"):
                reentered = True
                break
        assert reentered, f"Failed to re-enter Nether after seamless Overworld commit: {h.state()}"
        assert _ui(h).get("nether_lighting") is True, _ui(h)
    finally:
        try:
            h.raw_send("key w up")
        except Exception:
            pass
        try:
            if _ui(h).get("scrubbing"):
                h.rreturn("scrub cancel")
            h.rreturn("scrub off")
        except Exception:
            pass
        h.open_world(orig_world, seed=12345)


def test_150_villager_trading_ui_scrub_and_rollback(h):
    """Trading screen (Kind::Merchant) restores Trading UI instead of Inventory on scrub preview, scrub commit, and F6/F7 disk rollback."""
    setup_clean_env(h)
    h.tp(0.5, 65.0, 0.5)
    h.command("kill @e[tag=test150_vil]")
    h.command("clear @s")
    h.command("give @s minecraft:emerald 16")
    h.select_slot(0)
    h.wait(3)
    h.command(
        'summon minecraft:villager 0.5 65.0 2.5 '
        '{VillagerData:{profession:"minecraft:farmer",level:2,type:"minecraft:plains"},'
        'Offers:{Recipes:[{buy:{id:"minecraft:emerald",count:1},sell:{id:"minecraft:bread",count:6},maxUses:16,xp:2},'
        '{buy:{id:"minecraft:emerald",count:2},sell:{id:"minecraft:pumpkin_pie",count:4},maxUses:16,xp:2}]},'
        'Tags:["test150_vil"],NoAI:1b}'
    )
    h.wait(5)
    assert h.has_entity("@e[tag=test150_vil]"), "Farmer villager did not spawn"
    ents = h.entities(16, "minecraft:villager").get("entities", [])
    assert ents, f"Villager missing in entities query: {h.entities(16)}"
    villager_id = ents[0]["id"]

    def _slot_map(scr):
        return {s["slot"]: s for s in scr.get("slots", []) if isinstance(s, dict) and "slot" in s}

    def _total_item(inv, item_id):
        return int(inv.get("counts", {}).get(item_id, 0))

    h.rreturn("scrub on")
    h.wait(10)

    try:
        # 1) Open villager trading screen and place 2 emeralds in payment slot 600
        look_res = h.raw_send(f"look-at entity {villager_id}")
        assert look_res.get("error") is None, look_res
        h.raw_send("mouse right click")
        h.wait(4)
        ui_open = _ui(h)
        scr_open = h.screen()
        assert ui_open["screen"] == "inventory", ui_open
        assert ui_open.get("station_kind") == "merchant", ui_open
        assert ui_open.get("station_merchant_open") is True, (
            f"Trading screen did not initialize MerchantState before rewind: {ui_open}"
        )
        assert (ui_open.get("station_merchant_offers") or 0) >= 2, ui_open
        assert scr_open.get("screen") == "station" and scr_open.get("station") == "Merchant", scr_open

        h.click_slot(0)
        h.wait(1)
        h.click_slot(600, right=True)
        h.wait(1)
        h.click_slot(600, right=True)
        h.wait(1)
        h.click_slot(0)
        h.wait(4)

        slots_open = _slot_map(h.screen())
        assert slots_open.get(600, {}).get("item") == "minecraft:emerald", f"slot 600={slots_open.get(600)} all={slots_open}"
        assert slots_open.get(650, {}).get("item") == "minecraft:bread", f"slot 650={slots_open.get(650)} all={slots_open}"
        trade_tick = _tick(h)

        # 2) Close trading UI to Playing so timeline contains Playing -> Trading -> Playing
        h.raw_send("key esc tap")
        h.wait(8)
        assert _ui(h)["screen"] == "playing", _ui(h)
        assert _total_item(h.inventory(), "minecraft:emerald") == 16, h.inventory()
        playing_tick = _tick(h)

        # 3) Scrub preview back into Trading: must show Merchant UI (NOT Inventory fallback)
        h.raw_send("key u tap")
        h.wait(2)
        assert _ui(h)["scrubbing"] is True
        _scrub_seek_to_tick(h, trade_tick)
        h.wait(2)
        ui_prev = _ui(h)
        scr_prev = h.screen()
        assert ui_prev["screen"] == "inventory", ui_prev
        assert ui_prev.get("station_kind") == "merchant", ui_prev
        assert ui_prev.get("station_merchant_open") is True, (
            f"Scrub preview fell back from Merchant to Inventory! ui={ui_prev}"
        )
        assert (ui_prev.get("station_merchant_offers") or 0) >= 2, ui_prev
        assert scr_prev.get("screen") == "station" and scr_prev.get("station") == "Merchant", scr_prev
        assert _slot_map(scr_prev).get(600, {}).get("item") == "minecraft:emerald", (
            f"prev slot 600={_slot_map(scr_prev).get(600)} ui={ui_prev}"
        )

        SCRATCH_DIR.mkdir(parents=True, exist_ok=True)
        h.raw_send(f"screenshot {SCRATCH_DIR / 'scrub_merchant_preview.png'}")
        h.wait(1)

        # Scrubbing forward out of Merchant must NOT duplicate payment items into inventory
        _scrub_seek_to_tick(h, playing_tick)
        h.wait(2)
        ui_fwd = _ui(h)
        assert ui_fwd["screen"] == "playing", ui_fwd
        assert _total_item(h.inventory(), "minecraft:emerald") == 16, (
            f"Closing Merchant station during scrub preview duplicated emeralds! inv={h.inventory()}"
        )

        # Seek back into Merchant and COMMIT scrub
        _scrub_seek_to_tick(h, trade_tick)
        h.wait(2)
        h.raw_send("key enter tap")
        h.wait(4)
        ui_comm = _ui(h)
        scr_comm = h.screen()
        assert ui_comm["scrubbing"] is False, ui_comm
        assert ui_comm["screen"] == "inventory", ui_comm
        assert ui_comm.get("station_kind") == "merchant", ui_comm
        assert ui_comm.get("station_merchant_open") is True, (
            f"Scrub commit opened Inventory instead of Trading! ui={ui_comm}"
        )
        assert (ui_comm.get("station_merchant_offers") or 0) >= 2, ui_comm
        assert ui_comm.get("pointer_captured") is False, ui_comm
        assert scr_comm.get("screen") == "station" and scr_comm.get("station") == "Merchant", scr_comm
        assert _slot_map(scr_comm).get(600, {}).get("item") == "minecraft:emerald", (
            f"commit slot 600={_slot_map(scr_comm).get(600)} slot650={_slot_map(scr_comm).get(650)} ui={ui_comm} inv={h.inventory()}"
        )
        assert _slot_map(scr_comm).get(650, {}).get("item") == "minecraft:bread", (
            f"commit slot 650={_slot_map(scr_comm).get(650)} ui={ui_comm}"
        )

        # Trade interactively on live server right after scrub commit (1 emerald -> 6 bread, leaving 1 emerald in slot 600)
        h.click_slot(650)
        h.wait(2)
        h.click_slot(1)
        h.wait(3)
        slots_after_commit_trade = _slot_map(h.screen())
        assert slots_after_commit_trade.get(600, {}).get("count") == 1, slots_after_commit_trade.get(600)
        assert _total_item(h.inventory(), "minecraft:bread") == 6, h.inventory()

        # Scrub start while inside Trading -> seek -> Esc cancel must stay in interactive Trading UI
        h.raw_send("key u tap")
        h.wait(2)
        assert _ui(h)["scrubbing"] is True and _ui(h).get("station_merchant_open") is True, _ui(h)
        h.raw_send("key left tap")
        h.wait(2)
        h.raw_send("key esc tap")
        h.wait(4)
        ui_cancel_trade = _ui(h)
        assert ui_cancel_trade["scrubbing"] is False, ui_cancel_trade
        assert ui_cancel_trade.get("station_kind") == "merchant" and ui_cancel_trade.get("station_merchant_open") is True, ui_cancel_trade
        slots_after_commit_trade = _slot_map(h.screen())

        # 4) F7 checkpoint inside Trading -> close/clear/purge_memory -> F8 disk rollback
        assert slots_after_commit_trade.get(650, {}).get("item") == "minecraft:bread", (
            f"Second bread trade output missing before F7: {slots_after_commit_trade.get(650)}"
        )
        h.raw_send("key key.keyboard.f7 tap")
        h.wait(3)

        h.raw_send("key esc tap")
        h.wait(3)
        h.command("clear @s")
        h.wait(2)
        h.raw_send("key e tap")
        h.wait(2)
        assert _ui(h).get("station_kind") is None, _ui(h)
        h.rreturn("purge_memory")
        h.wait(2)

        h.raw_send("key key.keyboard.f8 tap")
        ui_f7 = _ui(h)
        for _ in range(20):
            h.wait(1)
            ui_f7 = _ui(h)
            if ui_f7.get("station_kind") == "merchant":
                break
        scr_f7 = h.screen()
        assert ui_f7["screen"] == "inventory", ui_f7
        assert ui_f7.get("station_kind") == "merchant", ui_f7
        assert ui_f7.get("station_merchant_open") is True, (
            f"F7 disk rollback opened Inventory instead of Trading! ui={ui_f7}"
        )
        assert (ui_f7.get("station_merchant_offers") or 0) >= 2, ui_f7
        assert ui_f7.get("pointer_captured") is False, ui_f7
        assert scr_f7.get("screen") == "station" and scr_f7.get("station") == "Merchant", scr_f7
        assert _slot_map(scr_f7).get(600, {}).get("item") == "minecraft:emerald", (
            f"F7 slot 600={_slot_map(scr_f7).get(600)} slot650={_slot_map(scr_f7).get(650)} ui={ui_f7}"
        )
        assert _slot_map(scr_f7).get(650, {}).get("item") == "minecraft:bread", (
            f"F7 slot 650={_slot_map(scr_f7).get(650)} ui={ui_f7}"
        )

        h.raw_send(f"screenshot {SCRATCH_DIR / 'rollback_merchant_f7.png'}")
        h.wait(1)

        # Complete trade on server after F7 disk rollback to verify full live server binding
        h.click_slot(650, shift=True)
        h.wait(3)
        h.raw_send("key esc tap")
        h.wait(3)
        assert _total_item(h.inventory(), "minecraft:bread") == 12, (
            f"Post-F7 trading click did not complete server trade! inv={h.inventory()}"
        )
    finally:
        try:
            if _ui(h).get("scrubbing"):
                h.rreturn("scrub cancel")
            h.rreturn("scrub off")
        except Exception:
            pass
        try:
            if _ui(h).get("screen") != "playing":
                h.raw_send("key esc tap")
                h.wait(2)
        except Exception:
            pass
        h.command("kill @e[tag=test150_vil]")
