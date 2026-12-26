"""Scrubbing render clocks, section light, VFX, audio tape, cache GC, and movement freeze tests."""

from ..helpers import _parse_res, _setup_scrub, _server_tick, _scrub_seek_to_tick


def test_145_scrub_render_clocks_and_section_light(h):
    """Verify scrub rewinds client render clocks (world.game_time, texture_ticks, day_time) and chunk section light cleanly."""
    _setup_scrub(h)
    try:
        h.command("gamemode creative @s")
        # Build a sealed stone room around (10, 66, 10) with zero sky/block light.
        h.command("fill 6 64 6 14 70 14 minecraft:stone")
        h.command("fill 7 65 7 13 69 13 minecraft:air")
        h.command("time set 1000")
        h.command("tp @s 10.5 65.0 12.5 180 0")
        h.wait(12)

        def _block_light(x, y, z):
            res = h.raw_send(f"light {x} {y} {z} {x} {y} {z}")
            blk = res.get("block", "")
            assert len(blk) == 1 and blk != ".", f"Invalid light response at {(x, y, z)}: {res}"
            return int(blk, 16)

        light_dark = _block_light(10, 66, 10)
        assert light_dark == 0, f"Expected dark room before torch, got block_light={light_dark}"
        st_dark = _parse_res(h.rreturn("scrub status"))
        dark_tick = int(st_dark.get("render_game_time") or _server_tick(h))

        # Place torch and jump day_time forward.
        h.command("setblock 10 65 10 minecraft:torch")
        h.command("time set 13000")
        for _ in range(15):
            if _block_light(10, 66, 10) >= 12 and _server_tick(h) >= dark_tick + 18:
                break
            h.wait(2)
        light_lit = _block_light(10, 66, 10)
        assert light_lit >= 12, f"Expected bright room after torch, got block_light={light_lit}"

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), f"Scrub did not start: {res_s}"
        st_anchor = _parse_res(h.rreturn("scrub status"))
        anchor_gt = int(st_anchor["render_game_time"])
        anchor_tex = int(st_anchor["texture_ticks"])

        # Rewind back before torch & time jump.
        _scrub_seek_to_tick(h, dark_tick)
        st_prev = _parse_res(h.rreturn("scrub status"))
        prev_gt = int(st_prev["render_game_time"])
        prev_tex = int(st_prev["texture_ticks"])
        prev_day = int(st_prev["day_time"])
        assert prev_gt < anchor_gt - 15, f"render_game_time did not rewind: anchor={anchor_gt}, prev={prev_gt}"
        assert prev_tex < anchor_tex - 15, f"texture_ticks did not rewind: anchor={anchor_tex}, prev={prev_tex}"
        assert (prev_day % 24000) < 6000, f"day_time did not rewind in preview: {prev_day} (tod={prev_day % 24000})"

        light_prev = _block_light(10, 66, 10)
        assert light_prev == 0, f"Future torch light leaked into rewound preview: block_light={light_prev}"

        # Cancel must restore live clocks and torch light.
        h.rreturn("scrub cancel")
        h.wait(2)
        assert _block_light(10, 66, 10) >= 12, "Torch light not restored after scrub cancel"

        # Commit at dark moment removes torch and light cleanly.
        h.rreturn("scrub start")
        _scrub_seek_to_tick(h, dark_tick)
        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), f"Scrub commit failed: {res_c}"
        h.wait(1)
        assert _block_light(10, 66, 10) == 0, f"Light remained after dark scrub commit: {_block_light(10, 66, 10)}"
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("fill 6 64 6 14 70 14 minecraft:air")
        h.rreturn("scrub off")
        h.wait(2)


def test_146_scrub_visual_fx_eye_height_effects_and_titles(h):
    """Verify scrub records and smoothly rewinds eye_height (crouch), client potion effects, screen_fx (nausea), and titles."""
    _setup_scrub(h)
    try:
        h.command("gamemode survival @s")
        h.command("effect clear @s")
        h.command("title @s clear")
        h.command("fill -2 64 -2 2 64 2 minecraft:stone")
        h.command("fill -2 65 -2 2 69 2 minecraft:air")
        h.command("tp @s 0.5 65.0 0.5 0 0")
        h.wait(10)

        st_stand = _parse_res(h.rreturn("scrub status"))
        assert float(st_stand["eye_height"]) > 1.55, f"Expected standing eye_height ~1.62: {st_stand}"

        # Phase 1: Crouch + Nausea + Night Vision + Title.
        h.raw_send("key shift down")
        h.command("effect give @s minecraft:nausea 20 0 true")
        h.command("effect give @s minecraft:night_vision 20 0 true")
        h.command('title @s title "ScrubFX"')
        h.wait(16)
        st_fx = _parse_res(h.rreturn("scrub status"))
        t_phase1 = int(st_fx["render_game_time"])
        assert float(st_fx["eye_height"]) < 1.40, f"Expected crouched eye_height < 1.40: {st_fx}"
        assert int(st_fx["effects_count"]) >= 2, f"Expected >=2 client effects: {st_fx}"
        assert float(st_fx["nausea_fx"]) > 0.05, f"Expected nausea_fx > 0.05: {st_fx}"
        assert st_fx["has_title"] is True, f"Expected active title: {st_fx}"

        # Phase 2: Stand up, clear effects and titles, let nausea fade out.
        h.raw_send("key shift up")
        h.command("effect clear @s")
        h.command("title @s clear")
        h.wait(22)
        st_clear = _parse_res(h.rreturn("scrub status"))
        assert float(st_clear["eye_height"]) > 1.55, f"Expected standing eye_height after uncrouch: {st_clear}"
        assert int(st_clear["effects_count"]) == 0, f"Expected 0 effects after clear: {st_clear}"
        assert float(st_clear["nausea_fx"]) < 0.01, f"Expected nausea_fx faded out: {st_clear}"
        assert st_clear["has_title"] is False, f"Expected cleared title: {st_clear}"

        # Rewind preview back into exact peak tick of Phase 1.
        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s
        anchor1 = int(_parse_res(h.rreturn("scrub status"))["anchor_tick"])
        h.rreturn(f"scrub seek_ticks {t_phase1 - anchor1}")
        st_prev = _parse_res(h.rreturn("scrub status"))
        assert float(st_prev["eye_height"]) < 1.40, f"eye_height did not rewind to crouch in preview: {st_prev}"
        assert int(st_prev["effects_count"]) >= 2, f"Client potion effects did not rewind in preview: {st_prev}"
        assert float(st_prev["nausea_fx"]) > 0.05, f"screen_fx.nausea did not rewind in preview: {st_prev}"
        assert st_prev["has_title"] is True, f"Title did not rewind in preview: {st_prev}"

        # Cancel restores live clear state.
        h.rreturn("scrub cancel")
        h.wait(2)
        st_post_cancel = _parse_res(h.rreturn("scrub status"))
        assert float(st_post_cancel["eye_height"]) > 1.55, st_post_cancel
        assert int(st_post_cancel["effects_count"]) == 0, st_post_cancel
        assert float(st_post_cancel["nausea_fx"]) < 0.01, st_post_cancel
        assert st_post_cancel["has_title"] is False, st_post_cancel

        # Commit at exact Phase 1 peak tick preserves title, nausea FX & effects instead of wiping them on commit.
        h.rreturn("scrub start")
        anchor2 = int(_parse_res(h.rreturn("scrub status"))["anchor_tick"])
        h.rreturn(f"scrub seek_ticks {t_phase1 - anchor2}")
        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), res_c
        st_commit = _parse_res(h.rreturn("scrub status"))
        assert st_commit["has_title"] is True, f"Title wiped on scrub commit: {st_commit}"
        assert float(st_commit["nausea_fx"]) > 0.05, f"Nausea FX wiped on scrub commit: {st_commit}"
        assert int(st_commit["effects_count"]) >= 2, f"Effects wiped on scrub commit: {st_commit}"
    finally:
        try:
            h.raw_send("key shift up")
        except Exception:
            pass
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("effect clear @s")
        h.command("title @s clear")
        h.command("gamemode creative @s")
        h.rreturn("scrub off")
        h.wait(2)


def test_147_scrub_streaming_audio_tape(h):
    """Verify streaming tape-scrub audio captures volume/pitch, streams reverse & forward PCM, and silences immediately on pause."""
    _setup_scrub(h)
    try:
        h.command("gamerule spawn_mobs false")
        h.command("fill -2 64 -2 2 64 2 minecraft:stone")
        h.command("fill -2 65 -2 2 69 2 minecraft:air")
        h.command("tp @s 0.5 65.0 0.5 0 0")
        h.command("kill @e[type=!player]")
        h.wait(6)
        h.rreturn("scrub clear")
        h.wait(2)

        # Trigger a loud, sustained positional sound with explicit non-default volume & pitch.
        h.command("stopsound @s")
        h.command("execute at @s run playsound minecraft:block.bell.use master @s ~ ~ ~ 0.8 1.4")
        st_rec = {}
        for _ in range(10):
            h.wait(2)
            st_rec = _parse_res(h.rreturn("scrub status"))
            if int(st_rec.get("sounds", 0)) >= 1 and float(st_rec.get("last_sound_pitch", 0.0)) > 1.2:
                break
        assert int(st_rec["sounds"]) >= 1, f"Expected captured sounds >= 1: {st_rec}"
        assert float(st_rec["last_sound_pitch"]) > 1.2, (
            f"Expected captured sound pitch > 1.2 (real pitch, not hardcoded 1.0): {st_rec}"
        )
        assert float(st_rec["last_sound_vol"]) > 0.2, f"Expected positive captured volume: {st_rec}"
        # Wait remaining ticks so the OGG finishes decoding on the worker thread while inside bell decay.
        h.wait(16)

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s

        # Continuous reverse playback through the bell tail must stream non-zero PCM samples.
        h.rreturn("scrub play -1.0")
        h.wait(6)
        st_rev = _parse_res(h.rreturn("scrub status"))
        assert int(st_rev["audio_tape_frames"]) >= 2, f"Expected reverse tape audio frames >= 2: {st_rev}"
        assert int(st_rev["audio_tape_voices"]) >= 1, f"Expected active tape voice during reverse play: {st_rev}"
        assert float(st_rev["audio_tape_rms"]) > 0.0005, f"Expected non-zero tape RMS during reverse play: {st_rev}"
        assert int(st_rev["audio_tape_dir"]) == -1, f"Expected audio_tape_dir == -1 during reverse play: {st_rev}"

        # Pausing must immediately drop active voices and RMS to 0 (after fade-out tail).
        h.rreturn("scrub pause")
        h.wait(3)
        st_pause = _parse_res(h.rreturn("scrub status"))
        assert int(st_pause["audio_tape_voices"]) == 0, f"Tape voices did not silence on pause: {st_pause}"
        assert float(st_pause["audio_tape_rms"]) == 0.0, f"Tape RMS did not drop to 0 on pause: {st_pause}"
        assert int(st_pause["audio_tape_dir"]) == 0, f"Tape direction not 0 on pause: {st_pause}"

        # Playing forward through the same sound must stream forward PCM samples.
        h.rreturn("scrub play 1.0")
        st_fwd = {}
        best_fwd_rms = 0.0
        saw_fwd_voice = False
        saw_fwd_dir = False
        for _ in range(6):
            h.wait(1)
            st_fwd = _parse_res(h.rreturn("scrub status"))
            best_fwd_rms = max(best_fwd_rms, float(st_fwd.get("audio_tape_rms", 0.0)))
            if int(st_fwd.get("audio_tape_voices", 0)) >= 1:
                saw_fwd_voice = True
            if int(st_fwd.get("audio_tape_dir", 0)) == 1:
                saw_fwd_dir = True
            if (
                int(st_fwd.get("audio_tape_frames", 0)) > int(st_rev["audio_tape_frames"])
                and saw_fwd_voice
                and saw_fwd_dir
                and best_fwd_rms > 0.0005
            ):
                break
        assert int(st_fwd["audio_tape_frames"]) > int(st_rev["audio_tape_frames"]), (
            f"Expected additional tape frames during forward play: rev={st_rev}, fwd={st_fwd}"
        )
        assert saw_fwd_voice, f"Expected active tape voice during forward play: {st_fwd}"
        assert best_fwd_rms > 0.0005, (
            f"Expected non-zero tape RMS during forward play (best={best_fwd_rms}): {st_fwd}"
        )
        assert saw_fwd_dir, f"Expected audio_tape_dir == 1 during forward play: {st_fwd}"

        h.rreturn("scrub cancel")
        h.wait(2)
        st_done = _parse_res(h.rreturn("scrub status"))
        assert int(st_done["audio_tape_voices"]) == 0, f"Tape voices remained after cancel: {st_done}"
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("gamerule spawn_mobs true")
        h.rreturn("scrub off")
        h.wait(2)


def test_148_scrub_seamless_commit_prematerialize_and_speed_fov(h):
    """Verify background server.post pre-materialization cache hits on commit and legitimate Speed FOV is preserved."""
    _setup_scrub(h)
    try:
        h.command("gamemode survival @s")
        h.command("effect clear @s")
        h.command("fill -2 64 -2 2 64 2 minecraft:stone")
        h.command("fill -2 65 -2 2 69 2 minecraft:air")
        h.command("tp @s 0.5 65.0 0.5 0 0")
        h.wait(6)

        # Phase 1: Speed III active (non-sprinting, legitimate elevated FOV).
        h.command("effect give @s minecraft:speed 30 2 true")
        p_speed = {}
        for _ in range(15):
            p_speed = h.state().get("player", {})
            if float(p_speed.get("fov_modifier", 1.0)) > 1.15:
                break
            h.wait(2)
        assert not p_speed.get("sprinting", False), f"Expected non-sprinting Speed III state: {p_speed}"
        assert float(p_speed.get("fov_modifier", 1.0)) > 1.15, (
            f"Expected Speed III fov_modifier > 1.15 before scrub: {p_speed}"
        )
        phase1_tick = _server_tick(h)

        # Phase 2: Modify a block and clear speed.
        h.command("setblock 2 65 0 minecraft:gold_block")
        h.command("effect clear @s")
        for _ in range(15):
            blk_now = str(h.block(2, 65, 0)).lower()
            fov_now = float(h.state().get("player", {}).get("fov_modifier", 1.0))
            if "gold_block" in blk_now and fov_now < 1.05:
                break
            h.wait(2)

        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s
        _scrub_seek_to_tick(h, phase1_tick)
        # Wait briefly for non-blocking server.post pre-materialization of settled target tick.
        st_prev = _parse_res(h.rreturn("scrub status"))
        target_tick = int(round(float(st_prev["current_time"])))
        for _ in range(25):
            st_prev = _parse_res(h.rreturn("scrub status"))
            target_tick = int(round(float(st_prev["current_time"])))
            if int(st_prev["premat_cached_tick"]) == target_tick:
                break
            h.wait(2)
        hits_before = int(st_prev["premat_cache_hits"])
        assert int(st_prev["premat_cached_tick"]) == target_tick, (
            f"Background pre-materialization did not warm target tick {target_tick}: {st_prev}"
        )

        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), res_c

        st_after = _parse_res(h.rreturn("scrub status"))
        assert int(st_after["premat_cache_hits"]) >= hits_before + 1, (
            f"Commit did not hit pre-materialized cache: before={hits_before}, after={st_after}"
        )

        p_after = h.state().get("player", {})
        assert not p_after.get("sprinting", False), f"Unexpected sprinting after commit: {p_after}"
        assert float(p_after.get("fov_modifier", 1.0)) > 1.12, (
            f"Legitimate Speed III FOV was slammed to 1.0 on scrub commit: {p_after}"
        )
        assert "air" in str(h.block(2, 65, 0)).lower(), f"Block did not roll back: {h.block(2, 65, 0)}"
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("effect clear @s")
        h.command("setblock 2 65 0 minecraft:air")
        h.command("gamemode creative @s")
        h.rreturn("scrub off")
        h.wait(2)


def test_149_scrub_preview_cache_pool_gc_and_item_merge(h):
    """Verify paused zero-work preview frame cache, item stack merge count rewind, entity pool GC, and O(N) particles."""
    _setup_scrub(h)
    try:
        h.command("fill -4 64 -4 8 64 4 minecraft:stone")
        h.command("fill -4 65 -4 8 70 4 minecraft:air")
        h.command("tp @s 0.5 65.0 0.5 -90 10")
        h.wait(2)
        h.command("kill @e[type=minecraft:item]")
        h.command("kill @e[tag=t149_tmp]")
        h.wait(4)

        # Phase 1: Single dropped diamond stack (count=17; finite PickupDelay so vanilla allows merging).
        h.command(
            'summon minecraft:item 3.5 65.2 0.5 {Item:{id:"minecraft:diamond",count:17},PickupDelay:400}'
        )
        h.wait(12)
        st_p1 = _parse_res(h.rreturn("scrub status"))
        t_phase1 = int(st_p1["render_game_time"])
        assert int(st_p1["dropped_max_count"]) == 17, f"Expected single dropped item count=17: {st_p1}"
        pool_mobs_p1 = int(st_p1["pool_mobs"])
        pool_ents_p1 = int(st_p1["pool_ents"])

        # Phase 2: Merge second diamond stack (count 17 -> 34), spawn temporary mobs & boats, plus dense particle burst.
        h.command(
            'summon minecraft:item 3.5 65.2 0.5 {Item:{id:"minecraft:diamond",count:17},PickupDelay:400}'
        )
        for i in range(4):
            h.command(
                f'summon minecraft:zombie {4.5 + i} 65.0 2.5 '
                f'{{NoAI:1b,CustomName:"t149_z{i}",Tags:["t149_tmp"]}}'
            )
        # Spawn 3 visually identical zombies to verify cross-mob template deduplication.
        for i in range(3):
            h.command(
                f'summon minecraft:zombie {4.5 + i} 65.0 3.5 '
                f'{{NoAI:1b,CustomName:"t149_dup",Tags:["t149_tmp"]}}'
            )
        for i in range(3):
            h.command(f'summon minecraft:oak_boat {4.5 + i} 65.0 -2.5 {{Tags:["t149_tmp"]}}')
        h.command("particle minecraft:flame 3.5 66.0 0.5 1.0 1.0 1.0 0.05 300 force @s")
        h.wait(28)

        st_p2 = _parse_res(h.rreturn("scrub status"))
        assert int(st_p2["dropped_max_count"]) == 34, f"Expected merged dropped item count=34: {st_p2}"
        assert int(st_p2["pool_mobs"]) >= pool_mobs_p1 + 5, f"Pool did not track distinct mob templates: p1={pool_mobs_p1}, p2={st_p2}"
        assert int(st_p2["pool_ents"]) >= pool_ents_p1 + 3, f"Pool did not track new boats: p1={pool_ents_p1}, p2={st_p2}"

        # Enter scrub, rewind to exact Phase 1 tick (strictly before merge, zombies, and boats), and pause.
        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s
        anchor = int(_parse_res(h.rreturn("scrub status"))["anchor_tick"])
        h.rreturn(f"scrub seek_ticks {t_phase1 - anchor}")
        h.wait(6)

        st_prev = _parse_res(h.rreturn("scrub status"))
        assert int(st_prev["dropped_max_count"]) == 17, (
            f"Dropped item stack count did not rewind across merge in preview: {st_prev}"
        )
        assert int(st_prev["preview_cache_hits"]) >= 2, (
            f"Zero-work paused preview frame cache did not hit while stationary: {st_prev}"
        )

        # Exercise sub-tick O(N) particle matching over the particle burst, then return to Phase 1 and commit.
        h.rreturn("scrub seek_ticks 14.5")
        h.wait(2)
        h.rreturn("scrub seek_ticks -14.5")
        res_c = h.rreturn("scrub commit")
        assert "committed" in str(res_c).lower(), res_c

        st_after = _parse_res(h.rreturn("scrub status"))
        assert int(st_after["pool_mobs"]) <= int(st_p2["pool_mobs"]) - 3, (
            f"Pool GC did not free discarded future mob templates: p2={st_p2}, after={st_after}"
        )
        assert int(st_after["pool_ents"]) <= int(st_p2["pool_ents"]) - 3, (
            f"Pool GC did not free discarded future non-mob entities: p2={st_p2}, after={st_after}"
        )
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("kill @e[type=minecraft:item]")
        h.command("kill @e[tag=t149_tmp]")
        h.rreturn("scrub off")
        h.wait(2)


def test_151_scrub_freezes_player_water_current_and_gravity(h):
    """During scrub preview (including pause cache and reverse play/pause), player physics (water current & gravity) must stay frozen."""
    _setup_scrub(h)
    try:
        h.command("gamemode creative @s")
        h.command("fill -2 64 -2 2 64 16 minecraft:stone")
        h.command("fill -1 65 -1 1 68 15 minecraft:air")
        h.command("fill -2 65 -2 -2 68 16 minecraft:stone")
        h.command("fill 2 65 -2 2 68 16 minecraft:stone")
        h.command("fill -1 65 -2 1 68 -2 minecraft:stone")
        h.command("fill -1 65 16 1 68 16 minecraft:stone")
        h.command("setblock 0 65 0 minecraft:water")
        for _ in range(30):
            if "water" in str(h.block(0, 65, 4).get("block", "")).lower():
                break
            h.wait(2)
        assert "water" in str(h.block(0, 65, 4).get("block", "")).lower(), "Water channel did not flow to z=4"

        # Verify water current carries survival player before scrub.
        h.command("gamemode survival @s")
        h.tp(0.5, 65.0, 2.0)
        h.wait(12)
        pos_flow = h.state().get("player", {}).get("position", [0, 0, 0])
        assert pos_flow[2] > 2.3, f"Water current did not push player before scrub (invalid baseline): {pos_flow}"

        # Reset into active current, play a few ticks, enter scrub and pause.
        h.tp(0.5, 65.0, 2.0)
        h.wait(8)
        res_s = h.rreturn("scrub start")
        assert "started" in str(res_s).lower(), res_s
        h.rreturn("scrub play -1.0")
        h.wait(4)
        h.rreturn("scrub pause")
        h.wait(2)

        st_paused = h.state()
        t_paused = int(st_paused.get("ticks", 0))
        pos_paused = list(st_paused.get("player", {}).get("position", [0, 0, 0]))
        assert 0.0 < pos_paused[0] < 1.0 and pos_paused[2] >= 1.5, f"Unexpected paused position in water: {pos_paused}"

        # Hold stationary paused preview for >1s while water surrounds the player.
        h.wait(25)
        st_after = h.state()
        t_after = int(st_after.get("ticks", 0))
        pos_after = list(st_after.get("player", {}).get("position", [0, 0, 0]))
        assert t_after >= t_paused + 20, f"Client ticks did not advance during scrub wait: {t_paused} -> {t_after}"
        drift = max(abs(pos_after[i] - pos_paused[i]) for i in range(3))
        assert drift < 1e-4, (
            f"Player physics leaked during paused scrub in water current! paused={pos_paused}, after={pos_after}, drift={drift:.6f}"
        )

        # Cancel scrub and confirm normal water physics resumes.
        res_x = h.rreturn("scrub cancel")
        assert "cancel" in str(res_x).lower(), res_x
        h.tp(0.5, 65.0, 2.0)
        h.wait(12)
        pos_resumed = h.state().get("player", {}).get("position", [0, 0, 0])
        assert pos_resumed[2] > 2.3, f"Water current did not resume after scrub cancel: {pos_resumed}"

        # Part B: Mid-air freefall must also stay frozen during scrub pause.
        h.tp(0.5, 92.0, 2.0)
        h.wait(4)
        res_s2 = h.rreturn("scrub start")
        assert "started" in str(res_s2).lower(), res_s2
        h.rreturn("scrub pause")
        h.wait(2)
        pos_air0 = list(h.state().get("player", {}).get("position", [0, 0, 0]))
        assert pos_air0[1] > 75.0, f"Player already hit ground before air scrub check: {pos_air0}"
        h.wait(22)
        pos_air1 = list(h.state().get("player", {}).get("position", [0, 0, 0]))
        air_drift = max(abs(pos_air1[i] - pos_air0[i]) for i in range(3))
        assert air_drift < 1e-4, (
            f"Gravity leaked during paused mid-air scrub! before={pos_air0}, after={pos_air1}, drift={air_drift:.6f}"
        )
        h.rreturn("scrub cancel")
    finally:
        try:
            h.rreturn("scrub cancel")
        except Exception:
            pass
        h.command("gamemode creative @s")
        h.tp(0.5, 65.0, 0.5)
        h.command("fill -2 64 -2 2 68 16 minecraft:air")
        h.command("fill -2 64 -2 2 64 16 minecraft:grass_block")
        h.rreturn("scrub off")
        h.wait(2)
