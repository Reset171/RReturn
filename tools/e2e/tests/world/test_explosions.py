"""Tests 2, 3, 130, 156: Massive TNT explosions, future ignition isolation & TNT RNG window."""

import re
import time
from .. import setup_clean_env


def test_2_tnt_explosion_rollback(h):
    setup_clean_env(h)
    h.tp(200.5, 70, 200.5)
    h.command("fill 197 68 197 203 69 203 minecraft:stone")
    h.command("fill 197 70 197 203 74 203 minecraft:air")
    h.wait(3)

    h.rreturn("set")
    h.wait(2)

    h.command("fill 199 70 199 201 71 201 minecraft:tnt")
    h.command("summon tnt 200.5 70.0 200.5 {fuse:1s}")
    h.wait(8)

    crater = h.block(200, 69, 200)
    assert "stone" not in crater.get("block", ""), f"TNT did not destroy stone floor before rollback: {crater}"

    h.rreturn("load")
    h.wait(6)

    chk = h.block(200, 69, 200)
    assert "stone" in chk.get("block", ""), f"Crater remained after rollback, stone missing: {chk}"
    tnt_chk = h.block(200, 70, 200)
    assert "tnt" not in tnt_chk.get("block", ""), f"TNT blocks remained after rollback: {tnt_chk}"
    assert not h.has_entity("@e[type=tnt,distance=..16]"), "Primed TNT remained after rollback"


def test_3_tnt_future_chain_isolation(h):
    setup_clean_env(h)
    h.tp(300.5, 70, 300.5)
    h.command("fill 298 69 298 302 69 302 minecraft:bedrock")
    h.command("fill 299 70 299 301 70 301 minecraft:tnt")
    h.wait(3)

    h.rreturn("set")
    h.wait(2)

    h.command("summon tnt 300.5 71.0 300.5 {fuse:1s}")
    h.wait(8)

    destroyed = h.block(300, 70, 300)
    assert "tnt" not in destroyed.get("block", ""), f"TNT was not ignited in future timeline: {destroyed}"

    h.rreturn("load")
    h.wait(6)

    chk = h.block(300, 70, 300)
    assert "tnt" in chk.get("block", ""), f"TNT was destroyed by future explosion: {chk}"
    assert not h.has_entity("@e[type=tnt,distance=..16]"), "Future primed TNT leaked into past"
    h.command("fill 299 70 299 301 70 301 minecraft:air")
    h.wait(2)


def _capture_tnt_volume(h, server=False):
    prefix = "simulation blocks" if server else "blocks"
    s1 = h.raw_send(f"{prefix} -14 45 -14 24 64 24")
    s2 = h.raw_send(f"{prefix} -14 65 -14 24 85 24")
    return {
        "counts_low": s1.get("counts", {}),
        "counts_high": s2.get("counts", {}),
        "blocks_low": s1.get("blocks", []),
        "blocks_high": s2.get("blocks", []),
    }


def _step_until(h, target_gt, label, is_sprint=False):
    for _ in range(300):
        st = h.rreturn("status --json")
        gt = st.get("game_time", -1)
        if gt >= target_gt:
            return st
        if is_sprint:
            rem = target_gt - gt
            time.sleep(0.10 if rem > 80 else 0.03)
        else:
            h.wait(2)
    raise AssertionError(f"{label}: failed to reach game_time {target_gt}: {h.rreturn('status --json')}")


def _state_sig(st):
    sig = {
        "level_rng": st.get("level_rng"),
        "gaussian": st.get("level_rng_gaussian"),
        "random_tick_value": st.get("random_tick_value"),
        "mobs": st.get("server_mobs"),
        "dropped": st.get("server_dropped"),
        "tnts": st.get("server_tnts"),
        "blocks_queued": st.get("server_blocks_queued"),
        "fluids_queued": st.get("server_fluids_queued"),
        "digest": st.get("server_entities_digest"),
    }
    assert sig["level_rng"] is not None and sig["digest"], f"Missing server state telemetry: {st}"
    return sig


def _run_tnt11_chain_and_capture(h, label):
    st_pre = h.rreturn("status --json")
    gt_pre = st_pre["game_time"]
    pre_sig = _state_sig(st_pre)
    h.command("setblock 0 72 -1 minecraft:redstone_block")

    h.command("tick step 85")
    st_85 = _step_until(h, gt_pre + 85, f"{label}_t+85")
    h.wait(3)
    mid85_blocks = _capture_tnt_volume(h)
    mid85_srv_blocks = _capture_tnt_volume(h, server=True)
    mid85_sig = _state_sig(st_85)

    h.command("tick step 20")
    st_105 = _step_until(h, gt_pre + 105, f"{label}_t+105")
    h.wait(3)
    mid105_blocks = _capture_tnt_volume(h)
    mid105_srv_blocks = _capture_tnt_volume(h, server=True)
    mid105_sig = _state_sig(st_105)

    h.command("tick unfreeze")
    waited = 105
    for _ in range(60):
        st_now = h.rreturn("status --json")
        if st_now.get("server_tnts", 0) == 0 and not h.has_entity("@e[type=minecraft:tnt]"):
            break
        h.wait(10)
        waited += 10
    st_end = h.rreturn("status --json")
    assert st_end.get("server_tnts", 0) == 0 and not h.has_entity("@e[type=minecraft:tnt]"), (
        f"{label}: primed TNT did not finish exploding within {waited} ticks (server_tnts={st_end.get('server_tnts')})"
    )
    h.wait(4)
    h.command("tick freeze")
    h.wait(2)
    final_srv_blocks = _capture_tnt_volume(h, server=True)
    final_blocks = _capture_tnt_volume(h)
    for _ in range(25):
        if final_blocks == final_srv_blocks:
            break
        h.wait(2)
        final_blocks = _capture_tnt_volume(h)
    assert final_blocks["counts_high"].get("minecraft:tnt", 0) == 0, (
        f"{label}: unexploded TNT remained: {final_blocks['counts_high']}"
    )
    assert final_srv_blocks["counts_high"].get("minecraft:tnt", 0) == 0, (
        f"{label}: unexploded server TNT remained: {final_srv_blocks['counts_high']}"
    )
    return {
        "gt_pre": gt_pre,
        "pre_sig": pre_sig,
        "mid85_blocks": mid85_blocks,
        "mid85_srv_blocks": mid85_srv_blocks,
        "mid85_sig": mid85_sig,
        "mid105_blocks": mid105_blocks,
        "mid105_srv_blocks": mid105_srv_blocks,
        "mid105_sig": mid105_sig,
        "final_blocks": final_blocks,
        "final_srv_blocks": final_srv_blocks,
    }


def _vol_diff_summary(base_vol, got_vol):
    diffs = []
    for k in ("counts_low", "counts_high"):
        if base_vol[k] != got_vol[k]:
            diffs.append(f"{k}: base={base_vol[k]} got={got_vol[k]}")
    for k in ("blocks_low", "blocks_high"):
        if base_vol[k] != got_vol[k]:
            b_set = set(map(repr, base_vol[k]))
            g_set = set(map(repr, got_vol[k]))
            only_b = sorted(b_set - g_set)[:3]
            only_g = sorted(g_set - b_set)[:3]
            diffs.append(f"{k}: len {len(base_vol[k])} vs {len(got_vol[k])}, -base={only_b}, +got={only_g}")
    return "; ".join(diffs)


def _assert_run_matches(label, run_x, baseline):
    assert run_x["pre_sig"] == baseline["pre_sig"], (
        f"{label} pre-ignition server state diverged! base={baseline['pre_sig']} got={run_x['pre_sig']}"
    )
    assert run_x["mid85_blocks"] == baseline["mid85_blocks"], (
        f"{label} +85t client blocks diverged! {_vol_diff_summary(baseline['mid85_blocks'], run_x['mid85_blocks'])}"
    )
    assert run_x["mid85_srv_blocks"] == baseline["mid85_srv_blocks"], (
        f"{label} +85t server blocks diverged! {_vol_diff_summary(baseline['mid85_srv_blocks'], run_x['mid85_srv_blocks'])}"
    )
    assert run_x["mid85_sig"] == baseline["mid85_sig"], (
        f"{label} +85t server entities/RNG diverged! base={baseline['mid85_sig']} got={run_x['mid85_sig']}"
    )
    assert run_x["mid105_blocks"] == baseline["mid105_blocks"], (
        f"{label} +105t client blocks diverged! {_vol_diff_summary(baseline['mid105_blocks'], run_x['mid105_blocks'])}"
    )
    assert run_x["mid105_srv_blocks"] == baseline["mid105_srv_blocks"], (
        f"{label} +105t server blocks diverged! {_vol_diff_summary(baseline['mid105_srv_blocks'], run_x['mid105_srv_blocks'])}"
    )
    assert run_x["mid105_sig"] == baseline["mid105_sig"], (
        f"{label} +105t server entities/RNG diverged! base={baseline['mid105_sig']} got={run_x['mid105_sig']}"
    )
    assert run_x["final_srv_blocks"] == baseline["final_srv_blocks"], (
        f"{label} final server crater diverged! {_vol_diff_summary(baseline['final_srv_blocks'], run_x['final_srv_blocks'])}"
    )
    assert run_x["final_blocks"] == baseline["final_blocks"], (
        f"{label} final client crater diverged! {_vol_diff_summary(baseline['final_blocks'], run_x['final_blocks'])}"
    )


def test_130_mass_tnt_fill_11x11_chain_determinism(h):
    """Full /fill ~ ~ ~ ~10 ~ ~10 minecraft:tnt chain explosion must be deterministic across F6/F7 (RAM & disk) and Scrub rewind."""
    setup_clean_env(h)
    try:
        h.command("gamemode creative")
        h.command("gamerule spawn_mobs false")
        h.command("kill @e[type=!player]")
        h.command("kill @e[type=!player]")
        h.command("fill -14 45 -14 24 59 24 minecraft:stone")
        h.command("fill -14 60 -14 24 71 24 minecraft:stone")
        h.command("fill -14 72 -14 24 92 24 minecraft:air")
        h.command("tp @s 0.5 72.0 0.5 0 0")
        h.ensure_loaded(10, 72, 10, timeout_ticks=120)
        h.command("kill @e[type=!player]")
        h.command("kill @e[type=!player]")
        h.command("fill ~ ~ ~ ~10 ~ ~10 minecraft:tnt")
        h.command("setblock -9 87 -9 minecraft:glass")
        h.command("tp @s -8.5 88.0 -8.5 -45 35")
        h.wait(4)

        init_vol = _capture_tnt_volume(h)
        assert init_vol["counts_high"].get("minecraft:tnt") == 121, (
            f"Expected 121 TNT blocks from /fill ~ ~ ~ ~10 ~ ~10 minecraft:tnt, got {init_vol['counts_high']}"
        )

        h.command("tick freeze")
        h.wait(2)
        h.rreturn("save tnt11_base")
        h.wait(2)

        run1 = _run_tnt11_chain_and_capture(h, "run1_baseline")
        init_stone = init_vol["counts_low"].get("minecraft:stone", 0) + init_vol["counts_high"].get("minecraft:stone", 0)
        final_stone = run1["final_blocks"]["counts_low"].get("minecraft:stone", 0) + run1["final_blocks"]["counts_high"].get("minecraft:stone", 0)
        assert final_stone < init_stone - 200, (
            f"11x11 TNT sheet did not carve expected stone crater: before={init_stone}, after={final_stone}"
        )

        h.rreturn("load tnt11_base")
        h.wait(2)
        run2 = _run_tnt11_chain_and_capture(h, "run2_ram_load")
        _assert_run_matches("RAM load", run2, run1)

        h.rreturn("purge_memory")
        h.wait(2)
        h.rreturn("load tnt11_base")
        h.wait(2)
        run3 = _run_tnt11_chain_and_capture(h, "run3_disk_load")
        _assert_run_matches("Disk load", run3, run1)

        h.rreturn("load tnt11_base")
        h.wait(2)
        h.rreturn("scrub clear")
        h.rreturn("scrub on")
        h.wait(4)
        h.command("tick unfreeze")
        h.wait(8)
        h.command("setblock 0 72 -1 minecraft:redstone_block")
        h.wait(105)

        h.rreturn("scrub start")
        h.wait(2)
        h.rreturn("scrub seek -30.0")
        h.wait(2)
        preview_vol = _capture_tnt_volume(h)
        assert preview_vol == init_vol, (
            f"Scrub preview before ignition did not match 121-TNT baseline! "
            f"clow1={init_vol['counts_low']} clowP={preview_vol['counts_low']} "
            f"chigh1={init_vol['counts_high']} chighP={preview_vol['counts_high']}"
        )
        h.rreturn("scrub commit")
        h.wait(2)
        h.rreturn("scrub off")
        h.command("tick freeze")
        h.wait(2)
        c4_0 = _capture_tnt_volume(h)
        srv4_0 = _capture_tnt_volume(h, server=True)
        assert c4_0 == init_vol and srv4_0 == init_vol, (
            f"Immediately after scrub commit+off, blocks did not match init_vol! "
            f"c4_0={c4_0['counts_high']} srv4_0={srv4_0['counts_high']} init={init_vol['counts_high']}"
        )

        run4 = _run_tnt11_chain_and_capture(h, "run4_after_scrub_commit")
        _assert_run_matches("Post-scrub-commit", run4, run1)
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.command("tick unfreeze")
        h.command("kill @e[type=!player]")
        h.command("fill -14 45 -14 24 64 24 minecraft:stone")
        h.command("fill -14 65 -14 24 85 24 minecraft:air")
        h.command("gamerule spawn_mobs true")
        h.command("gamemode survival")
        h.wait(2)


def _parse_motion_vec3(raw):
    tail = raw.split(":")[-1] if ":" in raw else raw
    nums = re.findall(r"[-+]?\d*\.?\d+(?:[eE][-+]?\d+)?", tail)
    if len(nums) != 3:
        return None
    return [float(x) for x in nums]


def _advance_frozen_ticks(h, n, label):
    ticks = int(n)
    gt0 = h.rreturn("status --json")["game_time"]
    if ticks >= 16:
        h.command(f"tick sprint {ticks}")
        return _step_until(h, gt0 + ticks, label, is_sprint=True)
    h.command(f"tick step {ticks}")
    return _step_until(h, gt0 + ticks, label, is_sprint=False)


def _prime_tnt_at_spot(h, x, y, z):
    h.command("kill @e[type=tnt]")
    h.command(f"setblock {x} {y} {z + 1} minecraft:air")
    h.command(f"setblock {x} {y} {z} minecraft:tnt")
    h.command(f"setblock {x} {y} {z + 1} minecraft:redstone_block")
    for _ in range(10):
        if h.has_entity("@e[type=tnt]"):
            break
        _advance_frozen_ticks(h, 1, "prime_tnt_wait")
    assert h.has_entity("@e[type=tnt]"), f"TNT at ({x}, {y}, {z}) did not prime"
    raw = h.data_get_entity("@e[type=tnt,limit=1,sort=nearest]", "Motion")
    vec = _parse_motion_vec3(raw)
    assert vec is not None, f"Could not parse TNT Motion from: {raw!r}"
    h.command("kill @e[type=tnt]")
    h.command(f"setblock {x} {y} {z + 1} minecraft:air")
    h.command(f"setblock {x} {y} {z} minecraft:air")
    return vec


def test_156_tnt_impulse_determinism(h):
    """True persisted TNT impulse & chain-fuse determinism across arbitrary delays (RAM, Disk, Scrub) + OFF fallback."""
    setup_clean_env(h)
    try:
        st_init = h.rreturn("status --json")
        assert st_init.get("det_tnt_impulse") is True, (
            f"Expected det_tnt_impulse to default to True (ON): {st_init}"
        )

        h.tp(360.5, 70.0, 360.5)
        h.command("fill 355 68 355 370 69 370 minecraft:stone")
        h.command("fill 355 70 355 370 76 370 minecraft:air")
        h.command("kill @e[type=!player]")
        for dx in (2.5, 3.0, 3.5):
            h.command(f"summon minecraft:chicken {360 + dx} 70.0 363.5 {{Tags:['t156_chicken'],NoAI:0b}}")
        h.command("tick freeze")
        h.wait(2)

        h.rreturn("save tnt156_base")
        h.wait(2)

        # 1) Default ON: first and second TNT at same block get distinct sequence angles.
        _advance_frozen_ticks(h, 4, "on_a")
        v_a1 = _prime_tnt_at_spot(h, 360, 70, 360)
        v_a2 = _prime_tnt_at_spot(h, 360, 70, 360)
        seq_delta = abs(v_a1[0] - v_a2[0]) + abs(v_a1[2] - v_a2[2])
        assert seq_delta > 1e-6, (
            f"Second TNT at same pos must use distinct seq angle: a1={v_a1}, a2={v_a2}"
        )

        # 2) RAM rollback + long delay (+140 ticks = 7s, well beyond any old window) with active mobs shifting world.random:
        #    both seq=0 and seq=1 must match identically (< 1e-9).
        h.rreturn("load tnt156_base")
        h.wait(2)
        _advance_frozen_ticks(h, 140, "on_ram_delay")
        v_ram1 = _prime_tnt_at_spot(h, 360, 70, 360)
        v_ram2 = _prime_tnt_at_spot(h, 360, 70, 360)
        assert max(abs(v_a1[i] - v_ram1[i]) for i in range(3)) < 1e-9, (
            f"RAM delayed TNT #1 diverged! base={v_a1} ram={v_ram1}"
        )
        assert max(abs(v_a2[i] - v_ram2[i]) for i in range(3)) < 1e-9, (
            f"RAM delayed TNT #2 diverged! base={v_a2} ram={v_ram2}"
        )

        # 3) Disk rollback (purge_memory + load) + even longer delay (+220 ticks = 11s):
        #    persisted tnt_seq must survive disk roundtrip and match identically.
        h.rreturn("purge_memory")
        h.wait(2)
        h.rreturn("load tnt156_base")
        h.wait(2)
        _advance_frozen_ticks(h, 220, "on_disk_delay")
        v_disk1 = _prime_tnt_at_spot(h, 360, 70, 360)
        assert max(abs(v_a1[i] - v_disk1[i]) for i in range(3)) < 1e-9, (
            f"Disk delayed TNT #1 diverged! base={v_a1} disk={v_disk1}"
        )

        # 4) Scrub rewind: ignite TNT #1 (advances seq 0->1), rewind via scrub, wait +50t, ignite again -> must match seq=0!
        h.rreturn("load tnt156_base")
        h.wait(2)
        h.rreturn("scrub clear")
        h.rreturn("scrub on")
        h.wait(4)
        gt_scrub0 = h.rreturn("status --json")["game_time"]
        _advance_frozen_ticks(h, 4, "scrub_pre")
        v_pre = _prime_tnt_at_spot(h, 360, 70, 360)
        assert max(abs(v_a1[i] - v_pre[i]) for i in range(3)) < 1e-9, (
            f"Pre-scrub TNT #1 diverged! base={v_a1} pre={v_pre}"
        )
        _advance_frozen_ticks(h, 6, "scrub_after")
        gt_scrub1 = h.rreturn("status --json")["game_time"]
        h.rreturn("scrub start")
        h.wait(2)
        h.rreturn(f"scrub rewind_ticks {gt_scrub1 - gt_scrub0}")
        h.wait(2)
        h.rreturn("scrub commit")
        h.wait(2)
        h.rreturn("scrub off")
        h.wait(2)
        _advance_frozen_ticks(h, 50, "scrub_delay")
        v_scrub1 = _prime_tnt_at_spot(h, 360, 70, 360)
        assert max(abs(v_a1[i] - v_scrub1[i]) for i in range(3)) < 1e-9, (
            f"Scrub commit delayed TNT #1 diverged! base={v_a1} scrub={v_scrub1}"
        )

        # 5) Chain-primed short fuse & impulse determinism across arbitrary delay:
        #    a blast-ignited TNT must get identical short fuse (10..29) and Motion even when world.random shifted.
        h.rreturn("load tnt156_base")
        h.wait(2)
        h.command("setblock 366 70 360 minecraft:tnt")
        h.rreturn("save tnt156_chain")
        h.wait(2)

        def _capture_chain_primed(delay_ticks, lbl):
            _advance_frozen_ticks(h, delay_ticks, f"{lbl}_delay")
            h.command("summon minecraft:tnt 365.5 70.0 360.5 {fuse:1s}")
            _advance_frozen_ticks(h, 2, f"{lbl}_blast")
            assert h.has_entity("@e[type=tnt]"), f"{lbl}: chain-primed TNT did not spawn"
            raw_m = h.data_get_entity("@e[type=tnt,limit=1,sort=nearest]", "Motion")
            raw_f = h.data_get_entity("@e[type=tnt,limit=1,sort=nearest]", "fuse")
            vec = _parse_motion_vec3(raw_m)
            m_fuse = re.search(r"(-?\d+)[sS]?\s*$", str(raw_f).strip())
            assert vec is not None and m_fuse is not None, (
                f"{lbl}: failed to parse chain TNT Motion/fuse: {raw_m!r}, {raw_f!r}"
            )
            fuse_val = int(m_fuse.group(1))
            assert 8 <= fuse_val <= 30, f"{lbl}: expected short chain fuse in 8..30, got {fuse_val}"
            return vec, fuse_val

        chain_a_vec, chain_a_fuse = _capture_chain_primed(2, "chain_a")
        h.rreturn("load tnt156_chain")
        h.wait(2)
        chain_b_vec, chain_b_fuse = _capture_chain_primed(45, "chain_b")
        assert chain_b_fuse == chain_a_fuse, (
            f"Delayed chain-primed TNT fuse diverged! a={chain_a_fuse} b={chain_b_fuse}"
        )
        assert max(abs(chain_a_vec[i] - chain_b_vec[i]) for i in range(3)) < 1e-9, (
            f"Delayed chain-primed TNT Motion diverged! a={chain_a_vec} b={chain_b_vec}"
        )

        # 6) Toggle OFF: falls back to vanilla world.random so different tick delays produce different Motion.
        h.rreturn("load tnt156_base")
        h.wait(2)
        h.rreturn("tnt_impulse off")
        st_off = h.rreturn("status --json")
        assert st_off.get("det_tnt_impulse") is False, f"Expected det_tnt_impulse=False: {st_off}"

        _advance_frozen_ticks(h, 2, "off_a")
        v_off_a = _prime_tnt_at_spot(h, 360, 70, 360)

        h.rreturn("load tnt156_base")
        h.wait(2)
        _advance_frozen_ticks(h, 20, "off_b")
        v_off_b = _prime_tnt_at_spot(h, 360, 70, 360)
        off_delta = abs(v_off_a[0] - v_off_b[0]) + abs(v_off_a[2] - v_off_b[2])
        assert off_delta > 1e-6, (
            f"Expected vanilla OFF TNT Motion to vary across delays (a={v_off_a}, b={v_off_b})"
        )
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.rreturn("tnt_impulse on")
        h.command("tick unfreeze")
        h.command("kill @e[type=!player]")
        h.command("fill 355 68 355 370 76 370 minecraft:air")
        h.wait(2)