"""Scrubbing seamless hand swing, mob animations, particles, and spline playback tests."""

import re
import time
from ..helpers import _parse_res, _setup_scrub, _server_tick, _scrub_seek_to_tick, _query_gametime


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
                h.wait(3)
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
        t_mid = None
        for _ in range(8):
            h.wait(1)
            snap_f = _parse_res(h.rreturn("scrub continuity"))
            flames_f = [p for p in snap_f.get("particles", []) if p.get("ty") == "Flame"]
            if len(flames_f) == 16 and min(p.get("age", 0) for p in flames_f) >= 2:
                t_mid = int(snap_f.get("game_time", 0))
                break
        assert t_mid is not None, (
            f"Flame particles did not reach age >= 2 in preview warmup: {_parse_res(h.rreturn('scrub continuity'))}"
        )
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
