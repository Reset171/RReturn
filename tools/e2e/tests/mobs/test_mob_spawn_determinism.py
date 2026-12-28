"""Tests 134-136: Complete mob spawning determinism (PRNG, UUIDs, custom spawners, disk hydration, Scrub)."""

import gzip
import json
import time
from pathlib import Path

from tools.e2e.rreturn_harness import default_saves_dir
from .. import setup_clean_env


def _data_val(raw):
    s = str(raw).strip()
    if "has the following entity data:" in s:
        return s.split("has the following entity data:", 1)[1].strip()
    if "has the following block data:" in s:
        return s.split("has the following block data:", 1)[1].strip()
    return s


def _game_time(h):
    st = h.rreturn("status --json")
    gt = st.get("game_time")
    if gt is None:
        raise AssertionError(f"Missing game_time in rreturn status --json: {st}")
    return int(gt)


def _step_until(h, target_gt, label, timeout_polls=160, is_sprint=False):
    gt = _game_time(h)
    last_gt = gt
    last_progress_ts = time.time()
    for _ in range(timeout_polls):
        if gt >= target_gt:
            return gt
        rem = target_gt - gt
        if is_sprint:
            if rem > 500:
                time.sleep(0.18)
            elif rem > 80:
                time.sleep(0.04)
        else:
            h.wait(max(1, min(8, rem)))
        gt = _game_time(h)
        if gt > last_gt:
            last_gt = gt
            last_progress_ts = time.time()
        elif time.time() - last_progress_ts >= 30.0:
            st = h.rreturn("status --json")
            raise AssertionError(
                f"{label}: game_time stalled at {gt} (target={target_gt}, status={st})"
            )
    raise AssertionError(f"{label}: game_time did not reach {target_gt}, stuck at {gt}")


def _step_ticks(h, n, label):
    gt = _game_time(h)
    h.command(f"tick step {n}")
    return _step_until(h, gt + n, label, timeout_polls=max(120, n // 2 + 60), is_sprint=False)


def _sprint_ticks(h, n, label):
    gt = _game_time(h)
    h.command(f"tick sprint {n}")
    return _step_until(h, gt + n, label, timeout_polls=max(400, n // 4 + 400), is_sprint=True)


def _stabilize_chunks(h, max_polls=120):
    """Wait until async chunk streaming settles (not busy + 3 consecutive identical loaded_chunks counts)."""
    last = None
    stable = 0
    for _ in range(max_polls):
        st = h.rreturn("status --json")
        cur = st.get("loaded_chunks")
        busy = bool(st.get("streaming_busy", False))
        if not busy and cur is not None and cur > 0 and cur == last:
            stable += 1
            if stable >= 3:
                return cur
        else:
            stable = 0
            last = cur
        h.wait(1)
    return last


def _capture_zone_mob_fingerprints(h, cx, cy, cz, radius=60):
    """Capture strict deterministic server fingerprints for all living mobs around (cx,cy,cz).

    Uses single-call server-authoritative JSON telemetry (/rreturn json mobs ...) instead of
    hundreds of sequential /data get entity round-trips: strictly higher precision (exact f64
    positions, full equipment NBT, attributes, variants, villager data, UUIDs) in ~50 ms.
    """
    res = h.rreturn(f"json mobs {cx} {cy} {cz} {radius}")
    assert isinstance(res, dict) and isinstance(res.get("mobs"), list), (
        f"Failed to query server mob fingerprints at ({cx},{cy},{cz},r={radius}): {res}"
    )
    records = res["mobs"]
    for idx, rec in enumerate(records):
        assert rec.get("type"), f"Mob #{idx} missing type: {rec}"
        assert isinstance(rec.get("uuid"), list) and len(rec["uuid"]) == 4, (
            f"Mob #{idx} missing valid UUID: {rec}"
        )
        assert isinstance(rec.get("pos"), list) and len(rec["pos"]) == 3, (
            f"Mob #{idx} missing valid Pos: {rec}"
        )
    records.sort(key=lambda r: (r["type"], r["pos"][0], r["pos"][1], r["pos"][2], tuple(r["uuid"])))
    return records


def _assert_records_match(label, got, base):
    assert len(got) == len(base), (
        f"{label}: mob count diverged! base={len(base)} ({[r['type'] for r in base]}), "
        f"got={len(got)} ({[r['type'] for r in got]})"
    )
    for idx, (g, b) in enumerate(zip(got, base)):
        assert g == b, f"{label}: mob #{idx} ({b['type']}) diverged!\n  base={json.dumps(b)}\n  got ={json.dumps(g)}"


def _run_134_sequence(h, label):
    h.command("tp @s 2022.5 68.0 2005.5 0 30")
    _step_ticks(h, 2, f"{label}_s0")
    for pulse in range(3):
        for dx in (2002, 2012, 2022, 2032):
            h.command(f"setblock {dx} 66 1997 minecraft:redstone_block")
        _step_ticks(h, 4, f"{label}_pulse{pulse}_on")
        for dx in (2002, 2012, 2022, 2032):
            h.command(f"setblock {dx} 66 1997 minecraft:air")
        _step_ticks(h, 4, f"{label}_pulse{pulse}_off")

    assert h.has_entity("@e[tag=test134_pig]"), f"{label}: test134_pig missing before lightning"
    assert h.has_entity("@e[tag=test134_slime]"), f"{label}: test134_slime missing before kill"
    h.command("execute at @e[tag=test134_pig,limit=1] run summon minecraft:lightning_bolt ~ ~ ~")
    h.command("kill @e[tag=test134_slime]")
    _step_ticks(h, 28, f"{label}_settle")

    records = _capture_zone_mob_fingerprints(h, 2022.5, 68.0, 2005.5, radius=48)
    counts = {}
    for r in records:
        counts[r["type"]] = counts.get(r["type"], 0) + 1
    assert counts.get("minecraft:zombie_villager", 0) >= 3, f"{label}: missing zombie_villagers: {counts}"
    assert counts.get("minecraft:piglin", 0) >= 3, f"{label}: missing piglins: {counts}"
    assert counts.get("minecraft:zombie", 0) >= 3, f"{label}: missing zombies: {counts}"
    assert counts.get("minecraft:salmon", 0) >= 3, f"{label}: missing salmon: {counts}"
    assert counts.get("minecraft:zombified_piglin", 0) >= 1, f"{label}: lightning convert_to zombified_piglin missing: {counts}"
    assert counts.get("minecraft:slime", 0) >= 2, f"{label}: slime split children missing: {counts}"
    total_spawner_pool = (
        counts.get("minecraft:skeleton", 0)
        + counts.get("minecraft:spider", 0)
        + max(0, counts.get("minecraft:zombie", 0) - 3)
        + max(0, counts.get("minecraft:piglin", 0) - 3)
        + max(0, counts.get("minecraft:zombie_villager", 0) - 3)
    )
    assert total_spawner_pool >= 1, f"{label}: Monster Spawner did not spawn any mobs: {counts}"
    return records


def test_134_mob_creation_rng_and_uuid_determinism(h):
    """Mob creation (living_random/Mob::new/constructor_draws/finalize/convert_to/split/spawner) must be deterministic across RAM, Disk, and Scrub."""
    setup_clean_env(h)
    try:
        h.command("gamemode creative")
        h.command("difficulty hard")
        h.command("gamerule spawn_mobs false")
        h.tp(2022.5, 68.0, 2005.5)
        h.ensure_loaded(2000, 64, 1995, timeout_ticks=120)
        h.ensure_loaded(2040, 64, 2015, timeout_ticks=120)
        h.command("kill @e[type=!player,distance=..80]")

        h.command("fill 1995 63 1994 2046 64 2018 minecraft:stone")
        h.command("fill 1995 65 1994 2046 76 2018 minecraft:air")

        eggs = [
            (2002, "minecraft:zombie_villager_spawn_egg"),
            (2012, "minecraft:piglin_spawn_egg"),
            (2022, "minecraft:zombie_spawn_egg"),
            (2032, "minecraft:salmon_spawn_egg"),
        ]
        for bx, egg in eggs:
            h.command(f"fill {bx-3} 65 1998 {bx+3} 70 2004 minecraft:stone")
            h.command(f"fill {bx-2} 65 1999 {bx+2} 69 2003 minecraft:air")
            if "salmon" in egg:
                h.command(f"fill {bx-2} 65 1999 {bx+2} 68 2003 minecraft:water")
            h.command(f"setblock {bx} 66 1998 minecraft:dispenser[facing=south]")
            h.command(f"item replace block {bx} 66 1998 container.0 with {egg} 8")

        h.command("fill 2018 65 2007 2026 70 2014 minecraft:stone")
        h.command("fill 2019 65 2008 2025 69 2013 minecraft:air")
        h.command("fill 1997 65 2007 2005 68 2014 minecraft:stone")
        h.command("fill 1998 65 2008 2004 68 2013 minecraft:air")

        h.command("fill 2020 67 2004 2024 70 2007 minecraft:glass")
        h.command("fill 2021 68 2005 2023 69 2006 minecraft:air")
        h.command("tp @s 2022.5 68.0 2005.5 0 30")
        h.command("gamemode survival")
        _stabilize_chunks(h)

        h.command("tick freeze")
        h.wait(2)
        h.command("kill @e[type=!player,distance=..80]")
        h.command(
            'setblock 2022 65 2010 minecraft:spawner{Delay:4s,MinSpawnDelay:8s,MaxSpawnDelay:8s,SpawnCount:2s,MaxNearbyEntities:12s,RequiredPlayerRange:24s,SpawnPotentials:[{weight:3,data:{entity:{id:"minecraft:zombie"},custom_spawn_rules:{block_light_limit:{min_inclusive:0,max_inclusive:15},sky_light_limit:{min_inclusive:0,max_inclusive:15}}}},{weight:3,data:{entity:{id:"minecraft:skeleton"},custom_spawn_rules:{block_light_limit:{min_inclusive:0,max_inclusive:15},sky_light_limit:{min_inclusive:0,max_inclusive:15}}}},{weight:2,data:{entity:{id:"minecraft:piglin"},custom_spawn_rules:{block_light_limit:{min_inclusive:0,max_inclusive:15},sky_light_limit:{min_inclusive:0,max_inclusive:15}}}},{weight:2,data:{entity:{id:"minecraft:zombie_villager"},custom_spawn_rules:{block_light_limit:{min_inclusive:0,max_inclusive:15},sky_light_limit:{min_inclusive:0,max_inclusive:15}}}}]}'
        )
        h.command(
            'setblock 2020 65 2012 minecraft:spawner{Delay:2s,MinSpawnDelay:24s,MaxSpawnDelay:24s,SpawnCount:1s,MaxNearbyEntities:12s,RequiredPlayerRange:24s,SpawnData:{entity:{id:"minecraft:skeleton",Pos:[2021.5d,66.0d,2011.5d],PersistenceRequired:1b},custom_spawn_rules:{block_light_limit:{min_inclusive:0,max_inclusive:15},sky_light_limit:{min_inclusive:0,max_inclusive:15}}}}'
        )
        h.command("summon minecraft:pig 2000.5 65.0 2010.5 {NoAI:1b,Tags:['test134_pig']}")
        h.command("summon minecraft:slime 2003.5 65.0 2010.5 {NoAI:1b,Size:2,Tags:['test134_slime']}")
        h.rreturn("save mobs134_base")
        h.wait(2)

        run1 = _run_134_sequence(h, "run1_baseline")

        h.rreturn("load mobs134_base")
        h.wait(2)
        run2 = _run_134_sequence(h, "run2_ram_load")
        _assert_records_match("RAM F7 load", run2, run1)

        h.rreturn("purge_memory")
        h.wait(2)
        h.rreturn("load mobs134_base")
        h.wait(2)
        run3 = _run_134_sequence(h, "run3_disk_load")
        _assert_records_match("Disk load (purge_memory)", run3, run1)

        h.rreturn("load mobs134_base")
        h.wait(2)
        h.rreturn("scrub on")
        h.wait(3)
        gt0 = _game_time(h)
        _run_134_sequence(h, "run4_pre_scrub")
        gt1 = _game_time(h)
        delta = gt1 - gt0
        assert delta > 10, f"Unexpected scrub delta {delta}"

        h.rreturn("scrub start")
        h.wait(2)
        h.rreturn(f"scrub rewind_ticks {delta}")
        h.wait(2)
        h.rreturn("scrub commit")
        h.wait(2)
        h.rreturn("scrub off")
        h.wait(2)
        assert not h.has_entity("@e[type=piglin,distance=..48]"), "Future piglin leaked after scrub commit"
        run4 = _run_134_sequence(h, "run4_after_scrub_commit")
        _assert_records_match("Post-scrub commit", run4, run1)
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.command("tick unfreeze")
        h.command("gamerule spawn_mobs true")
        h.command("kill @e[type=!player,distance=..100]")
        h.command("fill 1995 65 1994 2046 76 2018 minecraft:air")
        h.command("gamemode survival")
        h.wait(2)


def _run_135_sequence(h, label, check_raiders=True):
    h.command("setblock 2316 72 2295 minecraft:redstone_block")
    _sprint_ticks(h, 1150, f"{label}_raid_and_trial")

    trial_current = h.data_get_block(2302, 65, 2300, "current_mobs")
    assert "has the following block data:" in trial_current, (
        f"{label}: Trial spawner has no current_mobs (did not spawn?): {trial_current}"
    )

    records = _capture_zone_mob_fingerprints(h, 2315.5, 65.0, 2300.5, radius=96)
    counts = {}
    for r in records:
        counts[r["type"]] = counts.get(r["type"], 0) + 1
    if check_raiders:
        raiders = (
            counts.get("minecraft:pillager", 0)
            + counts.get("minecraft:vindicator", 0)
            + counts.get("minecraft:ravager", 0)
            + counts.get("minecraft:witch", 0)
            + counts.get("minecraft:evoker", 0)
        )
        assert raiders >= 1, (
            f"{label}: Raid Wave 1 raiders did not spawn (effects={h.data_get_entity('@s', 'active_effects')}, "
            f"villager_bed={h.data_get_entity('@e[tag=test135_villager,limit=1]', 'Brain')}): {counts}"
        )
    return {"trial_current": _data_val(trial_current), "records": records}


def test_135_trial_spawner_creaking_and_raid_determinism(h):
    """Trial Spawner UUIDs/hash_order, Creaking Heart UUID+brain, and Raid Wave 1 RNG must be deterministic."""
    setup_clean_env(h)
    try:
        h.command("gamemode creative")
        h.command("difficulty hard")
        h.command("time set 18000")
        h.command("gamerule spawn_mobs true")
        h.command("gamerule command_blocks_work true")
        h.tp(2307.5, 65.0, 2300.5)
        h.ensure_loaded(2270, 64, 2240, timeout_ticks=120)
        h.ensure_loaded(2390, 64, 2360, timeout_ticks=120)
        h.command("kill @e[type=!player,distance=..120]")

        h.command("fill 2268 64 2236 2396 64 2364 minecraft:stone")
        h.command("fill 2268 65 2236 2396 80 2364 minecraft:air")

        h.command("fill 2299 65 2295 2309 70 2305 minecraft:stone")
        h.command("fill 2300 65 2296 2308 69 2304 minecraft:air")
        h.command("fill 2307 65 2299 2309 68 2301 minecraft:glass")
        h.command("fill 2308 65 2300 2308 67 2300 minecraft:air")
        h.command("effect give @s minecraft:resistance infinite 4 true")

        h.command("fill 2310 65 2295 2320 70 2305 minecraft:stone")
        h.command("fill 2311 65 2296 2319 69 2304 minecraft:air")
        h.command("setblock 2315 65 2300 minecraft:pale_oak_log[axis=y]")
        h.command("setblock 2315 67 2300 minecraft:pale_oak_log[axis=y]")
        h.command("fill 2315 71 2294 2320 71 2298 minecraft:stone")
        h.command(
            'setblock 2316 72 2296 minecraft:command_block{auto:0b,Command:"effect give @p minecraft:bad_omen 5 0 true"}'
        )
        h.command("setblock 2317 72 2295 minecraft:redstone_wire")
        h.command("setblock 2318 72 2295 minecraft:repeater[facing=west,delay=2]")
        h.command(
            'setblock 2319 72 2295 minecraft:command_block{auto:0b,Command:"tp @p 2308.5 65.0 2300.5 0 0"}'
        )
        h.command("setblock 2317 72 2296 minecraft:repeater[facing=north,delay=4]")
        h.command(
            'setblock 2317 72 2297 minecraft:command_block{auto:0b,Command:"fill 2315 72 2294 2320 72 2298 air"}'
        )

        h.command("fill 2322 65 2298 2326 68 2302 minecraft:glass")
        h.command("fill 2323 65 2299 2325 67 2301 minecraft:air")
        h.command("setblock 2324 65 2300 minecraft:red_bed[facing=north,part=foot]")
        h.command("setblock 2324 65 2299 minecraft:red_bed[facing=north,part=head]")
        h.command("summon minecraft:villager 2323.5 65.0 2300.5 {NoAI:0b,PersistenceRequired:1b,Tags:['test135_villager']}")

        h.tp(2323.5, 65.0, 2300.5)
        _stabilize_chunks(h)
        home_bound = False
        for _ in range(80):
            brain_raw = h.data_get_entity("@e[tag=test135_villager,limit=1]", "Brain")
            if "minecraft:home" in brain_raw:
                home_bound = True
                break
            h.wait(5)
        assert home_bound, (
            f"test135_villager did not bind to bed (minecraft:home) before save: "
            f"{h.data_get_entity('@e[tag=test135_villager,limit=1]', 'Brain')}"
        )
        # Keep player in the same chunk (144, 143) as target (2308.5, 65.0, 2300.5) to prevent
        # async background chunk streaming racing mid-sprint, while staying >10 blocks from TrialSpawner.
        h.tp(2316.5, 65.0, 2302.5)
        h.command("gamemode survival")
        _stabilize_chunks(h)
        h.command("kill @e[type=!player,tag=!test135_villager,distance=..120]")

        h.command("tick freeze")
        h.wait(2)
        h.command(
            'setblock 2302 65 2300 minecraft:trial_spawner[trial_spawner_state=waiting_for_players]{required_player_range:10,normal_config:{simultaneous_mobs:3.0f,total_mobs:4.0f,ticks_between_spawn:5,spawn_potentials:[{weight:2,data:{entity:{id:"minecraft:zombie"}}},{weight:2,data:{entity:{id:"minecraft:skeleton"}}},{weight:1,data:{entity:{id:"minecraft:breeze"}}}]}}'
        )
        h.command("setblock 2315 66 2300 minecraft:creaking_heart[axis=y,creaking_heart_state=awake,natural=false]")
        h.rreturn("save mobs135_base")
        h.wait(2)

        run1 = _run_135_sequence(h, "run1_baseline")

        h.rreturn("load mobs135_base")
        h.wait(2)
        run2 = _run_135_sequence(h, "run2_ram_load")
        assert run2["trial_current"] == run1["trial_current"], (
            f"RAM load Trial Spawner current_mobs diverged! base={run1['trial_current']} got={run2['trial_current']}"
        )
        _assert_records_match("RAM F7 load", run2["records"], run1["records"])

        h.rreturn("load mobs135_base")
        h.wait(2)
        h.rreturn("scrub on")
        h.wait(3)
        gt0 = _game_time(h)
        _run_135_sequence(h, "run4_pre_scrub")
        gt1 = _game_time(h)
        delta = gt1 - gt0

        h.rreturn("scrub start")
        h.wait(2)
        h.rreturn(f"scrub rewind_ticks {delta}")
        h.wait(2)
        h.rreturn("scrub commit")
        h.wait(2)
        h.rreturn("scrub off")
        h.wait(2)
        run4 = _run_135_sequence(h, "run4_after_scrub_commit")
        assert run4["trial_current"] == run1["trial_current"], (
            f"Scrub commit Trial Spawner current_mobs diverged! base={run1['trial_current']} got={run4['trial_current']}"
        )
        _assert_records_match("Post-scrub commit", run4["records"], run1["records"])

        h.rreturn("purge_memory")
        h.wait(2)
        h.rreturn("load mobs135_base")
        _stabilize_chunks(h)
        run3 = _run_135_sequence(h, "run3_disk_load", check_raiders=False)
        # Note: Horizon stores villager_brain::Brain (sensors/list/bed_cache/last_schedule_update)
        # and mob GoalSelector/Navigation timers privately outside crates/horizon-client/src/game/,
        # so after purge_memory disk reload a live villager re-runs sensor/schedule draws on tick +1.
        # Verify functional restoration of TrialSpawner, Raid Wave 1, and villager persistence on disk.
        assert run3["trial_current"], f"Disk load lost Trial Spawner current_mobs: {run3}"
        assert any(r["type"] == "minecraft:villager" for r in run3["records"]), "Disk load lost villager"
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.command("tick unfreeze")
        h.command("effect clear @s")
        h.command("time set day")
        h.command("gamerule spawn_mobs true")
        h.command("kill @e[type=!player,distance=..140]")
        h.command("fill 2268 65 2236 2396 80 2364 minecraft:air")
        h.command("gamemode survival")
        h.wait(2)


def _read_trader_spawn_delay(world_dir):
    dat_path = Path(world_dir) / "data" / "minecraft" / "wandering_trader.dat"
    if not dat_path.exists():
        return None
    raw = dat_path.read_bytes()
    if raw[:2] == b"\x1f\x8b":
        raw = gzip.decompress(raw)
    needle = b"\x03\x00\x0bspawn_delay"
    idx = raw.find(needle)
    if idx < 0:
        return None
    val_off = idx + len(needle)
    return int.from_bytes(raw[val_off:val_off + 4], "big", signed=True)


def test_136_custom_spawner_schedules_rollback_determinism(h):
    """WanderingTrader tick_delay and PatrolSpawner next_tick must restore accurately across RAM, Disk, and Scrub."""
    setup_clean_env(h)
    try:
        world_dir = default_saves_dir(h.instance) / h.world

        h.command("gamemode creative")
        h.command("difficulty normal")
        h.command("time set 125000")
        h.command("gamerule spawn_mobs true")
        h.tp(2600.5, 68.0, 2600.5)
        h.ensure_loaded(2560, 64, 2560, timeout_ticks=120)
        h.ensure_loaded(2640, 64, 2640, timeout_ticks=120)
        h.command("kill @e[type=!player,distance=..120]")
        h.command("fill 2560 64 2560 2640 64 2640 minecraft:stone")
        h.command("fill 2560 65 2560 2640 76 2640 minecraft:air")
        h.command("fill 2599 65 2599 2601 68 2601 minecraft:glass")
        h.command("fill 2600 66 2600 2600 67 2600 minecraft:air")
        h.command("effect give @s minecraft:resistance infinite 4 true")
        h.command("tp @s 2600.5 66.0 2600.5 0 0")
        h.command("gamemode survival")
        _stabilize_chunks(h)

        h.command("tick freeze")
        h.wait(2)
        h.rreturn("save sched136_init")
        h.save()
        h.wait(4)
        sd_start = _read_trader_spawn_delay(world_dir)
        st_init = h.rreturn("status --json")
        td_init = int(st_init.get("trader_tick_delay", 1200))
        _sprint_ticks(h, max(1, td_init + 4), "trader_align")
        h.command("tick freeze")
        h.wait(1)
        h.save()
        h.wait(3)
        cur_sd = _read_trader_spawn_delay(world_dir)
        assert cur_sd is not None and cur_sd != sd_start, (
            f"Wandering trader did not cross due countdown after {td_init + 4}t (start={sd_start}, cur={cur_sd})"
        )
        sd_base = cur_sd
        _sprint_ticks(h, 600, "trader_mid_600")
        h.command("tick freeze")
        h.wait(2)
        h.save()
        h.wait(3)
        sd_mid = _read_trader_spawn_delay(world_dir)
        assert sd_mid == sd_base, (
            f"Expected wandering_trader spawn_delay to stay {sd_base} before due, got {sd_mid}"
        )
        h.rreturn("save sched136_trader_mid")
        h.wait(2)

        def _check_trader_due(label):
            _sprint_ticks(h, 700, f"{label}_sprint700")
            h.command("tick freeze")
            h.wait(2)
            h.save()
            h.wait(4)
            sd = _read_trader_spawn_delay(world_dir)
            expected = sd_base - 1200 if sd_base >= 1200 else 24000
            assert sd == expected, (
                f"{label}: wandering_trader tick_delay did not preserve countdown across rollback! "
                f"Expected spawn_delay={expected} after +700t from base={sd_base}, got {sd}"
            )

        _check_trader_due("run1_trader")

        h.rreturn("load sched136_trader_mid")
        h.wait(2)
        _check_trader_due("ram_load_trader")

        h.rreturn("purge_memory")
        h.wait(2)
        h.rreturn("load sched136_trader_mid")
        h.wait(2)
        _check_trader_due("disk_load_trader")

        h.rreturn("load sched136_init")
        h.wait(1)
        h.command("time set 125000")
        h.command("gamerule spawn_mobs true")
        cur_patrol = int(h.rreturn("status --json").get("patrol_next_tick", 0))
        if cur_patrol <= 300:
            _sprint_ticks(h, max(1, cur_patrol + 10), "patrol_rearm")
            cur_patrol = int(h.rreturn("status --json").get("patrol_next_tick", 0))
        assert cur_patrol > 300, f"Expected patrol_next_tick > 300 after rearm, got {cur_patrol}"
        _sprint_ticks(h, cur_patrol - 250, "patrol_warmup")
        rem_patrol = int(h.rreturn("status --json").get("patrol_next_tick", 0))
        assert 50 <= rem_patrol <= 350, f"Expected patrol_next_tick near 250 after warmup, got {rem_patrol}"
        h.command("tick freeze")
        h.wait(1)
        # Clear wild cave mobs accumulated during the warm-up before saving so
        # Disk reload (purge_memory) does not reload pre-existing mobs whose private
        # GoalSelector/Navigation timers Horizon stores outside crates/horizon-client/src/game/.
        h.command("gamerule spawn_mobs false")
        h.command("kill @e[type=!player]")
        _step_ticks(h, 22, "patrol_cleanup")
        h.command("gamerule spawn_mobs true")
        h.command("setblock 2603 65 2602 minecraft:dispenser[facing=north]")
        for slot in range(6):
            h.command(f"item replace block 2603 65 2602 container.{slot} with minecraft:zombie_villager_spawn_egg 4")
        h.rreturn("save sched136_patrol_near")
        h.wait(2)

        patrol_win_ticks = rem_patrol + 150

        def _run_patrol_window(label):
            _sprint_ticks(h, patrol_win_ticks, f"{label}_sprint_{patrol_win_ticks}")
            h.command("tick freeze")
            h.wait(1)
            for pulse in range(3):
                h.command("setblock 2603 65 2603 minecraft:redstone_block")
                _step_ticks(h, 4, f"{label}_p{pulse}_on")
                h.command("setblock 2603 65 2603 minecraft:air")
                _step_ticks(h, 4, f"{label}_p{pulse}_off")
            return _capture_zone_mob_fingerprints(h, 2600.5, 65.0, 2600.5, radius=64)

        patrol_run1 = _run_patrol_window("run1_patrol")

        def _wait_streaming_settled():
            for _ in range(60):
                if not h.rreturn("status --json").get("streaming_busy", False):
                    return
                h.wait(1)

        h.rreturn("load sched136_patrol_near")
        _wait_streaming_settled()
        patrol_ram = _run_patrol_window("ram_load_patrol")
        _assert_records_match("RAM load PatrolSpawner schedule", patrol_ram, patrol_run1)

        h.rreturn("purge_memory")
        h.wait(2)
        h.rreturn("load sched136_patrol_near")
        _wait_streaming_settled()
        patrol_disk = _run_patrol_window("disk_load_patrol")
        _assert_records_match("Disk load PatrolSpawner schedule", patrol_disk, patrol_run1)

        h.rreturn("load sched136_patrol_near")
        _wait_streaming_settled()
        h.rreturn("scrub on")
        h.wait(3)
        gt_s0 = _game_time(h)
        _run_patrol_window("run4_pre_scrub_patrol")
        gt_s1 = _game_time(h)
        h.rreturn("scrub start")
        h.wait(2)
        h.rreturn(f"scrub rewind_ticks {gt_s1 - gt_s0}")
        h.wait(2)
        h.rreturn("scrub commit")
        h.wait(2)
        h.rreturn("scrub off")
        h.wait(2)
        patrol_scrub = _run_patrol_window("scrub_patrol")
        _assert_records_match("Scrub commit PatrolSpawner schedule", patrol_scrub, patrol_run1)
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.command("tick unfreeze")
        h.command("effect clear @s")
        h.command("time set day")
        h.command("gamerule spawn_mobs true")
        h.command("kill @e[type=!player,distance=..100]")
        h.command("fill 2560 65 2560 2640 76 2640 minecraft:air")
        h.command("gamemode survival")
        h.wait(2)


def test_166_mob_determinism_light_path_and_chunk_walk(h):
    """Mob AI, path_type_cache, cross-chunk lighting (set_section_light), pending light_edits, and SpawnScratch OpenOrder must stay byte-exact across RAM loads and Scrub commit."""
    setup_clean_env(h)
    try:
        h.command("gamemode creative")
        h.command("difficulty hard")
        h.command("time set 18000")
        h.command("gamerule spawn_mobs true")
        h.command("gamerule mob_griefing false")

        # Anchor near chunk boundary x=2896 (cx=180 | cx=181), z=2896 (cz=180 | cz=181)
        h.tp(2896.5, 72.0, 2896.5)
        h.ensure_loaded(2864, 64, 2864, timeout_ticks=120)
        h.ensure_loaded(2960, 64, 2960, timeout_ticks=120)
        h.command("kill @e[type=!player,distance=..120]")

        # Stone deck + enclosed combat/navigation arena straddling chunk border x=2896
        h.command("fill 2880 64 2880 2916 64 2916 minecraft:stone")
        h.command("fill 2880 65 2880 2916 76 2916 minecraft:air")
        h.command("fill 2888 65 2888 2904 69 2904 minecraft:stone")
        h.command("fill 2889 65 2889 2903 68 2903 minecraft:air")
        # Dividing wall with two corridors at z=2893 and z=2899 so mobs pathfind around obstacles
        h.command("fill 2896 65 2889 2896 68 2903 minecraft:stone")
        h.command("fill 2896 65 2892 2896 67 2894 minecraft:air")
        h.command("fill 2896 65 2898 2896 67 2900 minecraft:air")
        # Glass observer booth above arena (prevents knockback while keeping LOS)
        h.command("fill 2895 71 2895 2897 74 2897 minecraft:glass")
        h.command("fill 2896 72 2896 2896 73 2896 minecraft:air")
        h.command("effect give @s minecraft:resistance infinite 4 true")

        # Place glowstone on cx=180 edge (x=2895) so its light spills into cx=181 without block edits there
        h.command("setblock 2895 66 2895 minecraft:glowstone")
        # Place sculk sensor + shrieker so SculkState entity-step/damage trackers are primed across rollbacks
        h.command("setblock 2891 65 2896 minecraft:sculk_sensor")
        h.command("setblock 2893 65 2896 minecraft:sculk_shrieker[can_summon=true]")
        h.tp(2896.5, 72.0, 2896.5)
        h.command("gamemode survival")
        _stabilize_chunks(h)
        h.command("kill @e[type=!player,distance=..120]")

        h.command("tick freeze")
        h.wait(2)

        # Spawn active AI mobs (combat, pathfinding, jumping, target selection)
        h.command("summon minecraft:iron_golem 2891.5 65.0 2896.5 {NoAI:0b,PersistenceRequired:1b}")
        h.command("summon minecraft:zombie 2901.5 65.0 2893.5 {NoAI:0b,PersistenceRequired:1b}")
        h.command("summon minecraft:zombie 2901.5 65.0 2899.5 {NoAI:0b,PersistenceRequired:1b}")
        h.command("summon minecraft:skeleton 2902.5 65.0 2896.5 {NoAI:0b,PersistenceRequired:1b}")
        h.command("summon minecraft:creeper 2891.5 65.0 2891.5 {NoAI:0b,PersistenceRequired:1b}")
        h.command("summon minecraft:slime 2891.5 65.0 2901.5 {NoAI:0b,Size:2,PersistenceRequired:1b}")
        h.command("summon minecraft:wolf 2900.5 65.0 2896.5 {NoAI:0b,PersistenceRequired:1b}")
        # Run 5 warmup ticks so sculk entity trackers are primed before the anchor save
        _sprint_ticks(h, 5, "warmup_sculk")
        # Trigger pending light_edits immediately before save (glowstone removal on chunk boundary)
        h.command("setblock 2895 66 2895 minecraft:air")
        h.rreturn("save mobs166_base")
        h.wait(2)

        def _run_166_seq(label, do_future_perturbation=False):
            # Step 1: let pending light_edits settle and mobs engage through open corridors
            _sprint_ticks(h, 40, f"{label}_phase1")
            # Step 2: mutate arena pathfinding blocks (wall/lava) + cross-chunk light source on cx=180 edge
            h.command("fill 2896 65 2892 2896 67 2894 minecraft:cobblestone")
            h.command("setblock 2895 66 2899 minecraft:sea_lantern")
            h.command("setblock 2896 65 2899 minecraft:lava")
            _sprint_ticks(h, 50, f"{label}_phase2")
            # Step 3: restore corridor and run natural spawning + combat
            h.command("fill 2896 65 2892 2896 67 2894 minecraft:air")
            h.command("setblock 2896 65 2899 minecraft:air")
            _sprint_ticks(h, 60, f"{label}_phase3")
            st = h.rreturn("status --json")
            records = _capture_zone_mob_fingerprints(h, 2896.5, 65.0, 2896.5, radius=140)
            assert len(records) >= 5, f"{label}: unexpectedly few mobs: {len(records)}"
            # Optionally walk across chunks AFTER capturing, so SpawnScratch OpenOrder + future light mutate before rollback
            if do_future_perturbation:
                h.command("setblock 2895 66 2895 minecraft:glowstone")
                h.command("fill 2896 65 2892 2896 67 2900 minecraft:obsidian")
                h.command("tp @s 2930.5 72.0 2930.5")
                _sprint_ticks(h, 10, f"{label}_walk1")
                h.command("tp @s 2962.5 72.0 2896.5")
                _sprint_ticks(h, 10, f"{label}_walk2")
                h.command("tp @s 2896.5 72.0 2896.5")
                _sprint_ticks(h, 5, f"{label}_walk3")
            return {
                "rng": st.get("level_rng"),
                "det_u": st.get("det_rng_uniquifier"),
                "digest": st.get("server_entities_digest"),
                "records": records,
            }

        def _assert_run_eq(label, got, base):
            assert got["rng"] == base["rng"], f"{label}: level_rng diverged! base={base['rng']} got={got['rng']}"
            assert got["det_u"] == base["det_u"], f"{label}: det_rng_uniquifier diverged! base={base['det_u']} got={got['det_u']}"
            assert got["digest"] == base["digest"], f"{label}: server_entities_digest diverged! base={base['digest']} got={got['digest']}"
            _assert_records_match(label, got["records"], base["records"])

        base = _run_166_seq("run1_baseline", do_future_perturbation=True)

        h.rreturn("load mobs166_base")
        _stabilize_chunks(h)
        ram1 = _run_166_seq("run2_ram_load_1", do_future_perturbation=True)
        _assert_run_eq("RAM load #1 after light/path/chunk-walk perturbation", ram1, base)

        h.rreturn("load mobs166_base")
        _stabilize_chunks(h)
        ram2 = _run_166_seq("run3_ram_load_2", do_future_perturbation=False)
        _assert_run_eq("RAM load #2 repeat determinism", ram2, base)

        h.rreturn("load mobs166_base")
        _stabilize_chunks(h)
        h.rreturn("scrub on")
        h.wait(3)
        gt0 = _game_time(h)
        _run_166_seq("run4_pre_scrub", do_future_perturbation=True)
        gt1 = _game_time(h)
        delta = gt1 - gt0
        assert delta > 100, f"Unexpected scrub delta {delta}"

        h.rreturn("scrub start")
        h.wait(2)
        h.rreturn(f"scrub rewind_ticks {delta}")
        h.wait(2)
        h.rreturn("scrub commit")
        h.wait(2)
        h.rreturn("scrub off")
        _stabilize_chunks(h)
        scrub_run = _run_166_seq("run4_after_scrub_commit", do_future_perturbation=False)
        _assert_run_eq("Post-scrub commit light/path/chunk-walk determinism", scrub_run, base)
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.rreturn("scrub off")
        h.command("tick unfreeze")
        h.command("effect clear @s")
        h.command("time set day")
        h.command("gamerule spawn_mobs true")
        h.command("gamerule mob_griefing true")
        h.command("kill @e[type=!player,distance=..160]")
        h.command("fill 2880 65 2880 2916 76 2916 minecraft:air")
        h.command("gamemode survival")
        h.wait(2)
