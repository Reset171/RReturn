"""Scrubbing disk buffer spillover, cross-restart persistence, and LRU budget tests."""

import shutil
import tempfile
import time
from pathlib import Path
from tools.e2e.rreturn_harness import default_saves_dir
from ..helpers import _parse_res, _setup_scrub, _server_tick, _scrub_seek_to_tick, _query_gametime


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


def test_152_scrub_ram_to_disk_spill_and_hud_tint(h):
    """Default 4GB limit, RAM-to-disk spillover at 30s, HUD teal tint separation, and lossless disk scrub."""
    _setup_scrub(h)
    try:
        st_def = _parse_res(h.rreturn("scrub status"))
        assert st_def.get("scrub_disk_enabled") is False, (
            f"Expected scrub_disk_enabled=False by default: {st_def}"
        )
        assert st_def.get("disk_bytes", 0) == 0, (
            f"Expected zero scrub disk usage with disk spillover off by default: {st_def}"
        )
        assert st_def.get("scrub_disk_limit_mb") == 4096, f"Expected 4096 MB default: {st_def}"
        assert st_def.get("disk_limit_bytes") == 4096 * 1024 * 1024, (
            f"Expected 4 GiB limit bytes: {st_def}"
        )

        res_disk_on = h.rreturn("scrub disk on")
        assert "on" in str(res_disk_on).lower(), f"Failed to enable scrub disk: {res_disk_on}"
        st_on = _parse_res(h.rreturn("scrub status"))
        assert st_on.get("scrub_disk_enabled") is True, f"scrub_disk_enabled did not turn on: {st_on}"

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
        h.rreturn("scrub disk off")
        h.rreturn("scrub off")
        h.wait(2)


def test_153_scrub_disk_cross_restart_persistence_and_commit(h):
    """Exiting and reopening a world preserves scrub timeline on disk and supports commit across restarts."""
    orig_world = h.world
    test_world = f"rreturn_t153_disk_{int(time.time())}"
    try:
        h.open_world(test_world, seed=54321)
        _setup_scrub(h)
        h.rreturn("scrub disk on")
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
        assert st_s2.get("scrub_disk_enabled") is True, f"Scrub disk setting lost on reopen: {st_s2}"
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
            h.rreturn("scrub disk off")
            h.rreturn("scrub off")
        except Exception:
            pass
        shutil.rmtree(default_saves_dir() / test_world, ignore_errors=True)


def test_154_scrub_disk_circular_budget_eviction(h):
    """Enforcing disk budget evicts oldest segment groups FIFO while preserving newer rewindable timeline."""
    _setup_scrub(h)
    try:
        h.rreturn("scrub disk on")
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
        h.rreturn("scrub disk off")
        h.rreturn("scrub off")
        h.wait(2)


def test_158_scrub_instant_open_lazy_pools_and_rebase(h):
    """Reopening a world with disk scrub pools must defer heavy pool decode until needed and rebase early live templates cleanly."""
    w_test = f"rreturn_e2e_lazy_open_{int(time.time())}"
    try:
        h.open_world(w_test, seed=54321, mode="creative")
        h.rreturn("dev on")
        h.rreturn("scrub disk on")
        h.rreturn("scrub on")
        h.command("gamerule send_command_feedback true")

        h.tp(500.5, 80.0, 500.5)
        h.ensure_loaded(500, 64, 500)
        h.command("setblock 500 64 500 minecraft:gold_block")
        h.wait(6)
        h.tp(0.5, 65.0, 0.5)
        h.wait(20)

        h.command("setblock 0 64 0 minecraft:diamond_block")
        h.command(
            'summon minecraft:villager 4.5 65.0 4.5 {NoAI:1b,PersistenceRequired:1b,Tags:["lazy_disk_mob"],VillagerData:{profession:"minecraft:librarian",level:2}}'
        )
        h.command("particle minecraft:flame 2 66 2 0.1 0.1 0.1 0 5")
        h.wait(15)
        assert h.has_entity("@e[tag=lazy_disk_mob]"), "LazyDiskMob not spawned before reopen"
        t_disk = _query_gametime(h)

        # Mutate (500, 64, 500) and unload it before closing so s_unloaded.zseg holds history across restart.
        h.tp(500.5, 80.0, 500.5)
        h.ensure_loaded(500, 64, 500)
        h.command("setblock 500 64 500 minecraft:redstone_block")
        h.wait(6)
        h.tp(0.5, 65.0, 0.5)
        h.wait(20)

        h.command("setblock 0 64 0 minecraft:obsidian")
        h.wait(10)
        assert h.exit_to_title(timeout=45), "Failed to exit world to title"

        scrub_dir = default_saves_dir(h.instance) / w_test / "rreturn" / "scrub_timeline"
        assert (scrub_dir / "c_pool.zseg").is_file(), f"c_pool.zseg missing in {scrub_dir}"

        t0 = time.monotonic()
        h.open_world(w_test, seed=54321, mode="creative")
        open_elapsed = time.monotonic() - t0
        assert open_elapsed < 20.0, f"World reopen unexpectedly slow: {open_elapsed:.2f}s"

        # Immediately spawn live mob and particles before/during async pool load to exercise template rebasing.
        h.command(
            'summon minecraft:villager -4.5 65.0 -4.5 {NoAI:1b,PersistenceRequired:1b,Tags:["lazy_live_mob"],VillagerData:{profession:"minecraft:farmer",level:1}}'
        )
        h.command("particle minecraft:heart 0 66 0 0.1 0.1 0.1 0 5")
        h.wait(8)
        assert h.has_entity("@e[tag=lazy_live_mob]"), "LazyLiveMob not spawned after reopen"
        t_after_live = _query_gametime(h)

        h.command("setblock 0 64 0 minecraft:emerald_block")
        h.wait(15)

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), f"Failed to start scrub after reopen: {res_s}"

        # Preview post-reopen tick: both disk-era and early-rebased live villagers must be visible cleanly.
        _scrub_seek_to_tick(h, t_after_live)
        h.wait(2)
        ents_live = h.entities(radius=32, entity_type="minecraft:villager")
        assert len(ents_live.get("entities", [])) >= 2, (
            f"Expected both disk and rebased live villagers in preview at t_after_live={t_after_live}: {ents_live}"
        )

        # Preview pre-reopen disk tick: DiskRaw mob template must hydrate lazily on seek.
        _scrub_seek_to_tick(h, t_disk)
        h.wait(2)
        blk_prev = h.block(0, 64, 0).get("block", "")
        assert "diamond_block" in blk_prev, f"Expected diamond_block preview at t_disk={t_disk}, got {blk_prev}"
        ents_disk = h.entities(radius=32, entity_type="minecraft:villager")
        assert len(ents_disk.get("entities", [])) == 1, (
            f"Expected only LazyDiskMob preview at t_disk={t_disk}: {ents_disk}"
        )

        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), f"Commit to disk tick failed: {res_c}"
        h.wait(6)
        assert "diamond_block" in h.block(0, 64, 0).get("block", ""), "Block mismatch after commit"
        assert h.has_entity("@e[tag=lazy_disk_mob]"), "LazyDiskMob missing after commit"
        assert not h.has_entity("@e[tag=lazy_live_mob]"), "LazyLiveMob survived commit before its spawn"
        h.tp(500.5, 80.0, 500.5)
        h.ensure_loaded(500, 64, 500)
        assert "gold_block" in h.block(500, 64, 500).get("block", ""), (
            "Unloaded disk chunk at (500,64,500) lost after lazy commit"
        )
    finally:
        try:
            h.rreturn("scrub disk off")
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


def test_159_scrub_compact_tail_and_realtime_spillover(h):
    """Test 159: Real-time disk spillover below RAM eviction + compacted server tail segment."""
    import time

    w_test = f"{h.world}_159_compact_tail"
    world_dir = default_saves_dir(h.instance) / w_test
    try:
        h.open_world(w_test, seed=12345)
        h.command("gamerule doMobSpawning false")
        h.command("gamerule doDaylightCycle false")
        h.command("gamerule maxEntityCramming 0")
        h.command("weather clear")
        h.command("tp 0.5 65.0 0.5")
        h.wait(5)

        # Build a stone platform and pen for persistent villagers so none wander away.
        h.command("fill -2 64 -2 10 64 10 stone")
        h.command("fill -2 65 -2 10 68 10 air")
        h.command("fill 2 65 2 8 66 8 glass")
        h.command("fill 3 65 3 7 66 7 air")
        h.command("setblock 1 65 1 air")

        # Keep RAM history at default 1200s (24000 ticks) — real-time disk spill must start long before 20 min!
        h.rreturn("set history_seconds 1200")
        h.rreturn("scrub clear")
        h.rreturn("scrub disk on")
        h.rreturn("scrub on")
        h.wait(10)

        h.command("setblock 1 65 1 diamond_block")
        for i in range(30):
            x = 4.0 + (i % 3)
            z = 4.0 + ((i // 3) % 3)
            h.command(
                f'summon villager {x} 65.0 {z} {{PersistenceRequired:1b,CustomName:\'"v_{i}"\'}}'
            )
        h.wait(220)

        st_live = h.rreturn("scrub status")
        assert st_live.get("disk_client_segments", 0) >= 1, (
            f"Expected real-time client spillover well before 20 min RAM eviction: {st_live}"
        )
        assert st_live.get("disk_server_segments", 0) >= 1, (
            f"Expected real-time server spillover well before 20 min RAM eviction: {st_live}"
        )
        assert st_live.get("disk_bytes", 0) > 0, (
            f"Expected non-zero real-time disk_bytes before exit: {st_live}"
        )
        assert st_live.get("ram_min_tick", 10**9) <= st_live.get("disk_min_tick", -1), (
            f"Expected hot RAM to retain early ticks instead of premature eviction: {st_live}"
        )
        assert st_live.get("ram_server_min_tick", 10**9) <= st_live.get("disk_server_min_tick", -1), (
            f"Expected hot server RAM to retain early ticks: {st_live}"
        )

        # Enter a new partial tail segment and record two distinct states inside it.
        h.command("setblock 1 65 1 emerald_block")
        h.wait(10)
        st_target = h.rreturn("scrub status")
        target_tick = int(st_target["server_max_tick"])
        h.wait(25)
        h.command("setblock 1 65 1 gold_block")
        h.wait(10)

        ents_before_exit = h.entities(radius=32, entity_type="minecraft:villager").get("entities", [])
        assert len(ents_before_exit) == 30, (
            f"Expected 30 villagers before exit, got {len(ents_before_exit)}"
        )

        t0 = time.monotonic()
        h.exit_to_title(timeout=30)
        exit_secs = time.monotonic() - t0

        scrub_dir = world_dir / "rreturn" / "scrub_timeline"
        srv_segs = sorted(p for p in scrub_dir.glob("s_*.zseg") if p.name != "s_unloaded.zseg")
        cli_segs = sorted(scrub_dir.glob("c_*.zseg"))
        assert len(srv_segs) >= 2, f"Expected >=2 server zseg files, got {[p.name for p in srv_segs]}"
        assert len(cli_segs) >= 2, f"Expected >=2 client zseg files, got {[p.name for p in cli_segs]}"

        tail_size = srv_segs[-1].stat().st_size
        assert tail_size < 1536 * 1024, (
            f"Compacted server tail segment {srv_segs[-1].name} unexpectedly large: {tail_size} bytes "
            f"(all={[ (p.name, p.stat().st_size) for p in srv_segs ]})"
        )

        # Reopen world and verify tail-segment seek + rollback preserves both block state and all 30 villagers.
        h.open_world(w_test, seed=12345)
        h.wait(5)
        assert "gold_block" in h.block(1, 65, 1).get("block", ""), (
            "Expected gold_block after reopen before scrub rollback"
        )
        st_reopen = h.rreturn("scrub status")
        assert st_reopen.get("disk_server_max_tick", 0) >= target_tick, (
            f"Reopened scrub archive missing tail tick {target_tick}: {st_reopen}"
        )

        for _ in range(10):
            h.rreturn("scrub start")
            st_active = h.rreturn("scrub status")
            if st_active.get("active") is True:
                break
            h.wait(2)
        assert st_active.get("active") is True, f"Scrub did not start after reopen: {st_active}"
        delta_ticks = target_tick - float(st_active["current_time"])
        h.rreturn(f"scrub seek_ticks {delta_ticks}")
        h.rreturn("scrub commit")
        h.wait(5)

        assert "emerald_block" in h.block(1, 65, 1).get("block", ""), (
            f"Expected emerald_block restored at tail tick {target_tick} (got {h.block(1, 65, 1)})"
        )
        ents_after_commit = h.entities(radius=32, entity_type="minecraft:villager").get("entities", [])
        assert len(ents_after_commit) == 30, (
            f"Expected all 30 villagers restored from compacted tail segment, got {len(ents_after_commit)}"
        )
        return (
            f"exit={exit_secs:.2f}s srv_segs={len(srv_segs)} tail={srv_segs[-1].name}({tail_size}B) "
            f"live_disk={st_live.get('disk_bytes')}B"
        )
    finally:
        try:
            h.rreturn("scrub disk off")
            h.rreturn("scrub off")
        except Exception:
            pass
        h.exit_to_title(timeout=30)
        try:
            h.raw_send(f"world-delete {w_test} --confirm")
        except Exception:
            pass
        if world_dir.is_dir():
            shutil.rmtree(world_dir, ignore_errors=True)
