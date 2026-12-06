"""Tests 112-114: Multi-screen hotkeys, exact UI/cursor/chat restore, and reversible UI scrubbing."""

import re
import tempfile
import time
from pathlib import Path
from . import setup_clean_env

SCRATCH_DIR = Path(tempfile.gettempdir()) / "rreturn_e2e_screenshots"


def _ui(h):
    st = h.rreturn("ui state")
    assert isinstance(st, dict), f"Expected JSON from 'rreturn ui state', got: {st}"
    return st


def _tick(h):
    st = h.rreturn("status --json")
    assert isinstance(st, dict) and isinstance(st.get("game_time"), int), f"Invalid status JSON: {st}"
    return st["game_time"]


def _scrub_seek_to_tick(h, target_tick):
    info = h.rreturn("scrub seek_ticks 0")
    m = re.search(r"to tick\s+(-?\d+(?:\.\d+)?)\s+\(", str(info))
    assert m is not None, f"Unexpected scrub seek output: {info}"
    curr_tick = float(m.group(1))
    delta = round(float(target_tick) - curr_tick)
    res = h.rreturn(f"scrub seek_ticks {delta}")
    assert re.search(r"to tick\s+(-?\d+(?:\.\d+)?)\s+\(", str(res)) is not None, (
        f"Failed scrub seek to {target_tick} (delta={delta}): {res}"
    )


def test_112_scrub_blocks_chat_and_hud_controls(h):
    """T and / must never open Chat during active scrub; Enter commits, Esc cancels, dark HUD renders."""
    setup_clean_env(h)
    h.tp(0.5, 65.0, 0.5)
    h.rreturn("scrub on")
    h.wait(25)

    try:
        assert _ui(h)["pointer_captured"] is True, f"Expected captured pointer before scrub: {_ui(h)}"
        assert h.state().get("pointer_grabbed") is True, h.state()

        h.raw_send("key u tap")
        h.wait(2)
        ui = _ui(h)
        assert ui["scrubbing"] is True, f"Scrub did not start on U: {ui}"
        assert ui["pointer_captured"] is False, f"Cursor remained captured on Playing scrub start: {ui}"
        assert h.state().get("pointer_grabbed") is False, h.state()

        h.raw_send("key t tap")
        h.wait(2)
        h.raw_send("key slash tap")
        h.wait(2)
        assert h.screen().get("screen") == "playing", f"T or / opened chat during scrub: {h.screen()}"
        ui_mid = _ui(h)
        assert ui_mid["screen"] == "playing" and ui_mid["scrubbing"] is True, ui_mid

        h.raw_send("key f3 down")
        h.raw_send("key d tap")
        h.raw_send("key f3 up")
        h.wait(1)
        h.raw_send("key a tap")
        h.wait(2)
        SCRATCH_DIR.mkdir(parents=True, exist_ok=True)
        h.raw_send(f"screenshot {SCRATCH_DIR / 'scrub_playing.png'}")
        h.wait(1)

        hud_bounds = h.rreturn("ui scrub_hud")
        assert isinstance(hud_bounds, dict) and hud_bounds.get("capsule", [0, 0, 0, 0])[2] > 200, (
            f"Scrub HUD bounds invalid: {hud_bounds}"
        )

        h.raw_send("key enter tap")
        h.wait(3)
        ui_commit = _ui(h)
        assert ui_commit["scrubbing"] is False, f"Enter failed to commit scrub: {ui_commit}"
        assert h.screen().get("screen") == "playing"
        assert ui_commit["pointer_captured"] is True, f"Cursor stayed uncaptured after Playing commit: {ui_commit}"

        h.wait(8)
        h.raw_send("key u tap")
        h.wait(2)
        assert _ui(h)["scrubbing"] is True
        assert _ui(h)["pointer_captured"] is False
        h.raw_send("key left tap")
        h.wait(2)
        h.raw_send("key esc tap")
        h.wait(3)
        ui_cancel = _ui(h)
        assert ui_cancel["scrubbing"] is False, f"Esc failed to cancel scrub: {ui_cancel}"
        assert h.screen().get("screen") == "playing"
        assert ui_cancel["pointer_captured"] is True, f"Cursor stayed uncaptured after Playing cancel: {ui_cancel}"
    finally:
        if _ui(h).get("scrubbing"):
            h.rreturn("scrub cancel")
        h.rreturn("scrub off")
        h.wait(2)


def test_113_checkpoint_inside_creative_chat_and_containers(h):
    """F6/F7 inside Creative, Chat, and Chest restores exact tab, cursor item, unsent chat text, and container even across purge_memory."""
    setup_clean_env(h)
    h.tp(0.5, 65.0, 0.5)

    try:
        h.command("gamemode creative")
        h.wait(2)
        h.raw_send("key e tap")
        h.wait(3)
        ui_c = _ui(h)
        assert ui_c["screen"] == "creative", f"Expected creative screen: {ui_c}"
        cb_pos = ui_c["creative_tabs"].get("minecraft:colored_blocks")
        assert cb_pos, f"Colored blocks tab not exposed in creative_tabs: {ui_c['creative_tabs']}"
        h.raw_send(f"click-at {cb_pos[0]} {cb_pos[1]}")
        h.wait(2)
        ui_tab = _ui(h)
        assert ui_tab["creative_tab"] == "minecraft:colored_blocks", f"Tab didn't switch: {ui_tab}"

        slot0 = ui_tab["creative_slot0"]
        h.raw_send(f"click-at {slot0[0]} {slot0[1]}")
        h.wait(2)
        ui_cur = _ui(h)
        saved_carried = ui_cur["carried"]
        assert saved_carried is not None and ui_cur["carried_count"] >= 1, (
            f"Expected colored block carried on cursor: {ui_cur}"
        )

        h.raw_send("key f6 tap")
        h.wait(3)

        h.raw_send("key esc tap")
        h.wait(2)
        h.command("gamemode survival")
        h.command("clear @s")
        h.wait(2)
        h.rreturn("purge_memory")
        h.wait(2)

        h.raw_send("key key.keyboard.f7 tap")
        h.wait(5)
        ui_restored = _ui(h)
        assert ui_restored["screen"] == "creative", f"Expected return to creative: {ui_restored}"
        assert ui_restored["creative_tab"] == "minecraft:colored_blocks", (
            f"Expected minecraft:colored_blocks tab after rollback: {ui_restored}"
        )
        assert ui_restored["carried"] == saved_carried, (
            f"Expected carried cursor item {saved_carried}, got: {ui_restored}"
        )

        h.raw_send("key esc tap")
        h.wait(2)
        h.command("gamemode survival")
        h.command("clear @s")
        h.wait(2)

        h.raw_send("key t tap")
        h.wait(2)
        assert _ui(h)["screen"] == "chat"
        draft_text = "hello_unsent_chat"
        h.raw_send(f"type {draft_text}")
        for _ in range(5):
            h.raw_send("key left tap")
        h.wait(2)
        ui_chat = _ui(h)
        expected_cursor = len(draft_text) - 5
        assert ui_chat["chat_input"] == draft_text and ui_chat["chat_cursor"] == expected_cursor, (
            f"Chat pre-save mismatch: {ui_chat}"
        )

        h.raw_send("key f6 tap")
        h.wait(3)

        h.raw_send("key esc tap")
        h.wait(2)
        h.raw_send("key e tap")
        h.wait(2)
        assert _ui(h)["screen"] == "inventory"
        h.rreturn("purge_memory")
        h.wait(2)

        h.raw_send("key key.keyboard.f7 tap")
        h.wait(5)
        ui_chat_restored = _ui(h)
        assert ui_chat_restored["screen"] == "chat", f"Did not restore chat screen: {ui_chat_restored}"
        assert ui_chat_restored["chat_input"] == draft_text, (
            f"Did not restore unsent chat text: {ui_chat_restored}"
        )
        assert ui_chat_restored["chat_cursor"] == expected_cursor, (
            f"Did not restore chat cursor {expected_cursor}: {ui_chat_restored}"
        )
        h.raw_send("key esc tap")
        h.wait(2)

        h.command("setblock 0 65 2 minecraft:chest")
        h.command('data modify block 0 65 2 Items set value [{Slot:0b,id:"minecraft:diamond",count:5}]')
        h.wait(3)
        h.interact(0, 65, 2)
        h.wait(3)
        ui_box = _ui(h)
        assert ui_box["container"] == [0, 65, 2], f"Chest did not open: {ui_box}"

        h.click_slot(300)
        h.wait(2)
        assert _ui(h)["carried"] == "minecraft:diamond", f"Failed to pick diamond onto cursor: {_ui(h)}"

        h.raw_send("key f6 tap")
        h.wait(3)
        h.raw_send("key esc tap")
        h.wait(2)
        h.command("setblock 0 65 2 minecraft:air")
        h.command("clear @s")
        h.rreturn("purge_memory")
        h.wait(2)

        h.raw_send("key key.keyboard.f7 tap")
        h.wait(5)
        ui_box_restored = _ui(h)
        assert ui_box_restored["screen"] == "inventory" and ui_box_restored["container"] == [0, 65, 2], (
            f"Chest UI not restored on rollback: {ui_box_restored}"
        )
        assert ui_box_restored["carried"] == "minecraft:diamond", (
            f"Cursor diamond in chest not restored: {ui_box_restored}"
        )
        h.click_slot(300)
        h.wait(2)
        assert _ui(h)["carried"] is None
        h.raw_send("key esc tap")
        h.wait(2)
        block_items = h.data_get_block(0, 65, 2, "Items")
        assert "minecraft:diamond" in str(block_items), f"Server chest did not accept returned cursor item: {block_items}"
    finally:
        h.close_screen()
        h.command("setblock 0 65 2 minecraft:air")
        h.command("gamemode survival")
        h.command("clear @s")
        h.wait(2)


def test_114_text_focus_ctrl_u_and_reversible_ui_scrub(h):
    """Bare U types in text fields while Ctrl+U triggers scrub; Creative/Inventory/Chat/Cursor states scrub reversibly."""
    setup_clean_env(h)
    h.tp(0.5, 65.0, 0.5)
    h.rreturn("scrub on")
    h.wait(10)

    try:
        h.raw_send("key t tap")
        h.wait(2)
        h.raw_send("type test")
        h.raw_send("key u tap")
        h.raw_send("type u")
        h.wait(2)
        ui_type = _ui(h)
        assert ui_type["scrubbing"] is False, f"Bare U incorrectly triggered scrub while typing: {ui_type}"
        assert ui_type["chat_input"] == "testu", f"Bare U was swallowed from Chat input: {ui_type}"

        h.raw_send("key ctrl down")
        h.raw_send("key u tap")
        h.raw_send("key ctrl up")
        h.wait(2)
        assert _ui(h)["scrubbing"] is True, "Ctrl+U failed to trigger scrub inside focused Chat"
        h.raw_send("key esc tap")
        h.wait(2)
        assert _ui(h)["scrubbing"] is False
        h.raw_send("key esc tap")
        h.wait(2)

        h.command("gamemode creative")
        h.wait(2)
        h.raw_send("key e tap")
        h.wait(3)
        ui_1 = _ui(h)
        cb_pos = ui_1["creative_tabs"]["minecraft:colored_blocks"]
        h.raw_send(f"click-at {cb_pos[0]} {cb_pos[1]}")
        h.wait(2)
        slot0 = _ui(h)["creative_slot0"]
        h.raw_send(f"click-at {slot0[0]} {slot0[1]}")
        h.wait(2)
        item_t1 = _ui(h)["carried"]
        assert item_t1 is not None, f"Failed to pick item onto cursor at T1: {_ui(h)}"

        h.wait(20)

        h.raw_send("key esc tap")
        h.wait(2)
        h.command("clear @s")
        h.raw_send("key e tap")
        h.wait(2)
        ui_2 = _ui(h)
        bb_pos = ui_2["creative_tabs"].get("minecraft:building_blocks")
        if bb_pos:
            h.raw_send(f"click-at {bb_pos[0]} {bb_pos[1]}")
        h.wait(10)
        assert _ui(h)["carried"] is None

        h.raw_send("key u tap")
        h.wait(2)
        assert _ui(h)["scrubbing"] is True, "Bare U did not trigger scrub inside non-text Creative tab"

        h.rreturn("scrub seek -1.6")
        h.wait(2)
        SCRATCH_DIR.mkdir(parents=True, exist_ok=True)
        h.raw_send(f"screenshot {SCRATCH_DIR / 'scrub_creative.png'}")
        h.wait(1)

        ui_preview = _ui(h)
        assert ui_preview["creative_tab"] == "minecraft:colored_blocks", (
            f"Scrub preview did not rewind to colored_blocks: {ui_preview}"
        )
        assert ui_preview["carried"] == item_t1, (
            f"Scrub preview did not rewind cursor item to {item_t1}: {ui_preview}"
        )

        hud_bounds = h.rreturn("ui scrub_hud")
        ax, ay = hud_bounds["apply_center"]
        h.raw_send(f"click-at {ax} {ay}")
        h.wait(4)

        ui_final = _ui(h)
        assert ui_final["scrubbing"] is False, f"HUD Apply pill did not commit scrub: {ui_final}"
        assert ui_final["screen"] == "creative", f"Expected committed screen creative: {ui_final}"
        assert ui_final["creative_tab"] == "minecraft:colored_blocks", ui_final
        assert ui_final["carried"] == item_t1, f"Committed cursor mismatch: {ui_final}"

        h.raw_send("key esc tap")
        h.wait(2)
    finally:
        if _ui(h).get("scrubbing"):
            h.rreturn("scrub cancel")
        h.rreturn("scrub off")
        h.close_screen()
        h.command("gamemode survival")
        h.command("clear @s")
        h.wait(2)


def test_119_crafting_table_scrub_and_post_rollback_interaction(h):
    """Crafting Table keeps 3x3 grid across scrub preview/commit/cancel, F6/F7, and post-scrub right-click."""
    setup_clean_env(h)
    h.tp(0.5, 65.0, 0.5)
    h.command("setblock 0 65 2 minecraft:crafting_table")
    h.command("setblock 1 65 2 minecraft:chest")
    h.wait(4)
    h.rreturn("scrub on")
    h.wait(8)

    try:
        h.interact(0, 65, 2)
        h.wait(10)
        ui_open = _ui(h)
        assert ui_open["screen"] == "inventory", ui_open
        assert ui_open["craft_size"] == 3, f"Expected craft_size 3: {ui_open}"
        assert ui_open["craft_table"] == [0, 65, 2], f"Expected craft_table [0,65,2]: {ui_open}"
        craft_tick = _tick(h)
        h.wait(3)
        h.raw_send("key esc tap")
        h.wait(10)
        assert _ui(h)["screen"] == "playing"
        playing_tick = _tick(h)
        h.wait(3)

        h.raw_send("key u tap")
        h.wait(2)
        _scrub_seek_to_tick(h, craft_tick)
        h.wait(2)
        ui_prev = _ui(h)
        assert ui_prev["scrubbing"] is True
        assert ui_prev["pointer_captured"] is False, ui_prev
        assert ui_prev["screen"] == "inventory", f"Scrub preview closed craft table: {ui_prev}"
        assert ui_prev["craft_size"] == 3, f"Scrub collapsed 3x3 crafting table to 2x2: {ui_prev}"
        assert ui_prev["craft_table"] == [0, 65, 2], ui_prev
        scr_prev = h.screen()
        assert scr_prev.get("craft_size") == 3, scr_prev
        hud_craft = h.rreturn("ui scrub_hud")
        assert isinstance(hud_craft, dict) and hud_craft["capsule"][3] <= 24.0, (
            f"Expected compact 1-row scrub HUD when Inventory/Crafting is open: {hud_craft}"
        )

        _scrub_seek_to_tick(h, playing_tick)
        h.wait(2)
        ui_fwd_play = _ui(h)
        assert ui_fwd_play["screen"] == "playing" and ui_fwd_play["scrubbing"] is True, ui_fwd_play
        assert ui_fwd_play["pointer_captured"] is False, f"Re-grabbed cursor on Playing during scrub: {ui_fwd_play}"

        _scrub_seek_to_tick(h, craft_tick)
        h.wait(2)
        h.raw_send("key enter tap")
        h.wait(3)
        ui_comm = _ui(h)
        assert ui_comm["scrubbing"] is False
        assert ui_comm["pointer_captured"] is False, ui_comm
        assert ui_comm["screen"] == "inventory" and ui_comm["craft_size"] == 3, ui_comm
        assert ui_comm["craft_table"] == [0, 65, 2], ui_comm

        h.raw_send("key u tap")
        h.wait(2)
        assert _ui(h)["craft_size"] == 3, f"Opening scrub collapsed 3x3 craft table at anchor: {_ui(h)}"
        assert _ui(h)["pointer_captured"] is False
        _scrub_seek_to_tick(h, craft_tick)
        h.wait(2)
        h.raw_send("key esc tap")
        h.wait(3)
        ui_canc = _ui(h)
        assert ui_canc["scrubbing"] is False
        assert ui_canc["pointer_captured"] is False, ui_canc
        assert ui_canc["screen"] == "inventory" and ui_canc["craft_size"] == 3, ui_canc
        h.raw_send("key esc tap")
        h.wait(3)
        assert _ui(h)["pointer_captured"] is True, _ui(h)

        h.raw_send("look 0 25")
        h.wait(1)
        h.raw_send("mouse right click")
        h.wait(6)
        ui_post = _ui(h)
        scr_post = h.screen()
        assert ui_post["screen"] == "inventory", ui_post
        assert ui_post["craft_size"] == 3, f"Right-click crafting table opened 2x2 inventory instead of 3x3: {ui_post}"
        assert ui_post["craft_table"] == [0, 65, 2], ui_post
        assert scr_post.get("craft_size") == 3, scr_post

        h.rreturn("save ui_craft_slot")
        h.raw_send("key esc tap")
        h.wait(2)
        h.interact(1, 65, 2)
        h.wait(3)
        assert _ui(h)["container"] == [1, 65, 2]
        h.rreturn("load ui_craft_slot")
        h.wait(3)
        ui_loaded = _ui(h)
        assert ui_loaded["screen"] == "inventory" and ui_loaded["craft_size"] == 3, ui_loaded
        assert ui_loaded["craft_table"] == [0, 65, 2] and ui_loaded["container"] is None, ui_loaded
        h.raw_send("key esc tap")
        h.wait(2)
        h.interact(0, 65, 2)
        h.wait(3)
        assert _ui(h)["craft_size"] == 3
    finally:
        if _ui(h).get("scrubbing"):
            h.rreturn("scrub cancel")
        h.rreturn("scrub off")
        h.close_screen()
        h.command("setblock 0 65 2 minecraft:air")
        h.command("setblock 1 65 2 minecraft:air")
        h.wait(2)


def test_120_scrub_furnace_cooking_progress_client_sync(h):
    """Open Furnace client flame/arrow counters scrub smoothly backwards, forwards, and match server on commit."""
    setup_clean_env(h)
    h.tp(0.5, 65.0, 0.5)
    h.command(
        "setblock 1 65 2 minecraft:furnace"
        "{Items:[{Slot:0b,id:'minecraft:raw_iron',count:8},{Slot:1b,id:'minecraft:coal',count:4}]}"
    )
    h.wait(4)
    h.rreturn("scrub on")
    h.wait(8)

    try:
        h.interact(1, 65, 2)
        h.wait(5)
        ui_start = _ui(h)
        assert ui_start["screen"] == "inventory" and ui_start["container"] == [1, 65, 2], ui_start
        assert h.screen().get("screen") == "container", h.screen()
        h.wait(60)

        ui_live = _ui(h)
        be_live = ui_live.get("container_be")
        assert isinstance(be_live, dict) and be_live.get("kind") == "furnace", f"Missing furnace BE in UI state: {ui_live}"
        live_cook = be_live["cooking_timer"]
        live_lit = be_live["lit_remaining"]
        assert live_cook >= 50, f"Furnace did not progress live during open GUI: {be_live}"

        h.raw_send("key u tap")
        h.wait(2)
        h.rreturn("scrub seek_ticks -40")
        h.wait(2)
        ui_back = _ui(h)
        assert ui_back["scrubbing"] is True and ui_back["screen"] == "inventory" and ui_back["container"] == [1, 65, 2], ui_back
        assert h.screen().get("screen") == "container", h.screen()
        be_back = ui_back.get("container_be")
        assert isinstance(be_back, dict) and be_back.get("kind") == "furnace", ui_back
        back_cook = be_back["cooking_timer"]
        back_lit = be_back["lit_remaining"]
        assert back_cook <= live_cook - 25 and back_cook >= 5, (
            f"Furnace arrow progress froze instead of rewinding: live={live_cook}, rewound={back_cook}, be={be_back}"
        )
        assert back_lit >= live_lit + 25, (
            f"Furnace flame remaining did not rewind: live={live_lit}, rewound={back_lit}"
        )

        h.rreturn("scrub seek_ticks 20")
        h.wait(2)
        be_fwd = _ui(h).get("container_be")
        assert isinstance(be_fwd, dict), _ui(h)
        fwd_cook = be_fwd["cooking_timer"]
        assert fwd_cook >= back_cook + 12 and fwd_cook <= live_cook - 10, (
            f"Furnace forward scrub did not advance cooking_timer smoothly: back={back_cook}, fwd={fwd_cook}, live={live_cook}"
        )

        h.raw_send("key enter tap")
        h.wait(3)
        ui_comm = _ui(h)
        assert ui_comm["scrubbing"] is False and ui_comm["screen"] == "inventory" and ui_comm["container"] == [1, 65, 2], ui_comm
        assert h.screen().get("screen") == "container", h.screen()
        be_comm = ui_comm.get("container_be")
        assert isinstance(be_comm, dict) and be_comm.get("kind") == "furnace", ui_comm
        assert abs(be_comm["cooking_timer"] - fwd_cook) <= 10, (
            f"Post-commit furnace cooking_timer mismatch: expected ~{fwd_cook}, got {be_comm}"
        )
    finally:
        if _ui(h).get("scrubbing"):
            h.rreturn("scrub cancel")
        h.rreturn("scrub off")
        h.close_screen()
        h.command("setblock 1 65 2 minecraft:air")
        h.wait(2)


def test_121_scrub_creative_survival_hud_mode_and_xp_transitions(h):
    """Scrubbing across Creative <-> Survival updates client HUD mode (no Survival hearts in Creative) and XP."""
    setup_clean_env(h)
    h.tp(0.5, 65.0, 0.5)
    h.rreturn("scrub on")
    h.wait(6)

    try:
        h.command("xp set @s 0 levels")
        h.command("gamemode creative")
        h.wait(20)
        ui_cr = _ui(h)
        assert ui_cr["creative"] is True and ui_cr["client_game_mode"] == 1, ui_cr
        cr_tick = _tick(h)
        h.wait(3)

        h.command("gamemode survival")
        h.command("xp set @s 7 levels")
        h.wait(20)
        ui_sv = _ui(h)
        assert ui_sv["creative"] is False and ui_sv["client_game_mode"] == 0 and ui_sv["xp_level"] == 7, ui_sv
        sv_tick = _tick(h)
        h.wait(3)

        h.raw_send("key u tap")
        h.wait(2)
        _scrub_seek_to_tick(h, cr_tick)
        h.wait(2)
        ui_rewound_cr = _ui(h)
        assert ui_rewound_cr["scrubbing"] is True
        assert ui_rewound_cr["creative"] is True and ui_rewound_cr["client_game_mode"] == 1, (
            f"Client remained in Survival HUD when scrubbed back to Creative: {ui_rewound_cr}"
        )
        assert h.state().get("gamemode") == "creative", h.state()

        _scrub_seek_to_tick(h, sv_tick)
        h.wait(2)
        ui_fwd_sv = _ui(h)
        assert ui_fwd_sv["creative"] is False and ui_fwd_sv["client_game_mode"] == 0, ui_fwd_sv
        assert ui_fwd_sv["xp_level"] == 7, f"Expected scrubbed client XP level 7: {ui_fwd_sv}"

        h.raw_send("key esc tap")
        h.wait(2)
        ui_canc = _ui(h)
        assert ui_canc["scrubbing"] is False
        assert ui_canc["creative"] is False and ui_canc["client_game_mode"] == 0 and ui_canc["xp_level"] == 7, ui_canc

        h.raw_send("key u tap")
        h.wait(2)
        _scrub_seek_to_tick(h, cr_tick)
        h.wait(2)
        h.raw_send("key enter tap")
        h.wait(4)
        ui_comm_cr = _ui(h)
        assert ui_comm_cr["scrubbing"] is False
        assert ui_comm_cr["creative"] is True and ui_comm_cr["client_game_mode"] == 1, (
            f"Committed rollback to Creative lost creative/instabuild flag: {ui_comm_cr}"
        )
        assert h.state().get("gamemode") == "creative", h.state()
    finally:
        if _ui(h).get("scrubbing"):
            h.rreturn("scrub cancel")
        h.rreturn("scrub off")
        h.command("gamemode survival")
        h.command("xp set @s 0 levels")
        h.wait(2)


def test_122_scrub_f3_f4_gamemode_switcher_display(h):
    """Scrubbing over recorded F3+F4 GameModeSwitcher frames displays the popup with exact selection & HUD mode."""
    orig_world = h.world
    cmds_world = f"{orig_world}_f3f4_{h.current_test_id}"
    h.open_world(cmds_world, seed=12345, mode="creative")

    try:
        h.rreturn("dev on")
        h.rreturn("scrub on")
        h.command("fill -3 64 -3 3 64 3 minecraft:stone")
        h.command("fill -3 65 -3 3 68 3 minecraft:air")
        h.tp(0.5, 65.0, 0.5)
        h.wait(10)
        assert h.state().get("gamemode") == "creative"

        h.raw_send("key f3 down")
        h.raw_send("key f4 tap")
        h.wait(8)
        ui_sw1 = _ui(h)
        assert h.screen().get("screen") == "gamemode-switcher", h.screen()
        assert ui_sw1["screen"] == "game_mode_switcher" and ui_sw1["gamemode_switcher_selected"] == 0, ui_sw1
        sw1_tick = _tick(h)
        h.wait(3)

        h.raw_send("key f4 tap")
        h.wait(10)
        ui_sw2 = _ui(h)
        assert ui_sw2["screen"] == "game_mode_switcher" and ui_sw2["gamemode_switcher_selected"] == 2, ui_sw2
        sw2_tick = _tick(h)
        h.wait(3)

        h.raw_send("key f3 up")
        h.wait(10)
        assert h.state().get("gamemode") == "adventure", h.state()

        h.raw_send("key u tap")
        h.wait(2)
        _scrub_seek_to_tick(h, sw2_tick)
        h.wait(2)
        ui_preview2 = _ui(h)
        assert ui_preview2["scrubbing"] is True
        assert h.screen().get("screen") == "gamemode-switcher", f"F3+F4 menu missing during scrub: {h.screen()}"
        assert ui_preview2["screen"] == "game_mode_switcher", ui_preview2
        assert ui_preview2["gamemode_switcher_selected"] == 2, ui_preview2
        assert ui_preview2["creative"] is True and ui_preview2["client_game_mode"] == 1, ui_preview2

        _scrub_seek_to_tick(h, sw1_tick)
        h.wait(2)
        ui_preview1 = _ui(h)
        assert ui_preview1["screen"] == "game_mode_switcher", ui_preview1
        assert ui_preview1["gamemode_switcher_selected"] == 0, ui_preview1
        assert ui_preview1["creative"] is True, ui_preview1

        h.raw_send("key esc tap")
        h.wait(2)
        ui_end = _ui(h)
        assert ui_end["scrubbing"] is False and ui_end["screen"] == "playing", ui_end
        assert h.state().get("gamemode") == "adventure", h.state()
    finally:
        try:
            h.raw_send("key f3 up")
        except Exception:
            pass
        try:
            if _ui(h).get("scrubbing"):
                h.rreturn("scrub cancel")
            h.rreturn("scrub off")
        except Exception:
            pass
        h.open_world(orig_world, seed=12345)


def test_125_chat_history_rollback_and_scrub(h):
    """Rollback (F6/F7 + disk purge) and Scrubbing (U) both preserve prior chat history and rewind post-point messages."""
    setup_clean_env(h)
    h.rreturn("dev on")
    h.rreturn("scrub on")
    h.tp(0.5, 65.0, 0.5)
    h.wait(5)

    def chat_texts():
        msgs = h.raw_send("messages 40").get("chat", [])
        ui_log = _ui(h).get("chat_log", [])
        return msgs, ui_log

    try:
        h.raw_send("chat alpha_before_cp")
        h.command("say srv_before_cp")
        h.wait(5)
        msgs_pre, log_pre = chat_texts()
        assert any("alpha_before_cp" in m for m in msgs_pre), f"Missing alpha_before_cp in messages: {msgs_pre}"
        assert any("alpha_before_cp" in m for m in log_pre), f"Missing alpha_before_cp in chat_log: {log_pre}"
        assert any("srv_before_cp" in m for m in msgs_pre), f"Missing srv_before_cp in messages: {msgs_pre}"
        assert any("srv_before_cp" in m for m in log_pre), f"Missing srv_before_cp in chat_log: {log_pre}"

        h.rreturn("set")
        h.wait(10)
        h.raw_send("chat beta_after_cp")
        h.command("say srv_after_cp")
        h.wait(5)
        msgs_post, log_post = chat_texts()
        assert any("beta_after_cp" in m for m in msgs_post), msgs_post
        assert any("srv_after_cp" in m for m in log_post), log_post
        assert "beta_after_cp" in _ui(h).get("chat_recent", []), _ui(h)

        h.rreturn("purge_memory")
        h.rreturn("load")
        h.wait(5)
        msgs_rb, log_rb = chat_texts()
        recent_rb = _ui(h).get("chat_recent", [])
        assert any("alpha_before_cp" in m for m in msgs_rb), f"Pre-CP chat lost from messages after F7: {msgs_rb}"
        assert any("alpha_before_cp" in m for m in log_rb), f"Pre-CP chat lost from chat_log after F7: {log_rb}"
        assert any("srv_before_cp" in m for m in msgs_rb), f"Pre-CP server chat lost after F7: {msgs_rb}"
        assert not any("beta_after_cp" in m for m in msgs_rb), f"Post-CP chat leaked in messages after F7: {msgs_rb}"
        assert not any("beta_after_cp" in m for m in log_rb), f"Post-CP chat leaked in chat_log after F7: {log_rb}"
        assert not any("srv_after_cp" in m for m in msgs_rb), f"Post-CP server chat leaked after F7: {msgs_rb}"
        assert "beta_after_cp" not in recent_rb, f"Post-CP sent history leaked after F7: {recent_rb}"

        h.wait(10)
        h.raw_send("chat scrub_t1_msg")
        for _ in range(15):
            msgs_t1, log_t1 = chat_texts()
            if any("scrub_t1_msg" in m for m in msgs_t1) and any("scrub_t1_msg" in m for m in log_t1):
                break
            h.wait(1)
        h.wait(6)
        t1_tick = _tick(h)
        h.wait(6)
        h.raw_send("chat scrub_t2_msg")
        for _ in range(15):
            msgs_before_u, log_before_u = chat_texts()
            if any("scrub_t2_msg" in m for m in msgs_before_u) and any("scrub_t2_msg" in m for m in log_before_u):
                break
            h.wait(1)
        h.wait(4)

        msgs_before_u, log_before_u = chat_texts()
        assert any("scrub_t2_msg" in m for m in msgs_before_u) and any("scrub_t2_msg" in m for m in log_before_u)

        h.raw_send("key u tap")
        h.wait(2)
        _scrub_seek_to_tick(h, t1_tick)
        h.wait(3)
        msgs_prev, log_prev = chat_texts()
        assert any("scrub_t1_msg" in m for m in log_prev), f"Expected scrub_t1_msg in scrub preview: {log_prev}"
        assert not any("scrub_t2_msg" in m for m in log_prev), f"Expected scrub_t2_msg rolled back in preview: {log_prev}"
        assert not any("scrub_t2_msg" in m for m in msgs_prev), f"Expected scrub_t2_msg rolled back in messages(): {msgs_prev}"

        h.raw_send("key esc tap")
        h.wait(3)
        msgs_esc, log_esc = chat_texts()
        assert any("scrub_t2_msg" in m for m in msgs_esc) and any("scrub_t2_msg" in m for m in log_esc), (
            f"Esc cancel did not restore future chat: msgs={msgs_esc} log={log_esc}"
        )

        h.raw_send("key u tap")
        h.wait(2)
        _scrub_seek_to_tick(h, t1_tick)
        h.wait(3)
        h.raw_send("key enter tap")
        h.wait(3)
        msgs_comm, log_comm = chat_texts()
        assert any("scrub_t1_msg" in m for m in log_comm), f"Committed chat lost scrub_t1_msg: {log_comm}"
        assert not any("scrub_t2_msg" in m for m in msgs_comm), f"Committed scrub kept future chat in messages: {msgs_comm}"
        assert not any("scrub_t2_msg" in m for m in log_comm), f"Committed scrub kept future chat in log: {log_comm}"
    finally:
        if _ui(h).get("scrubbing"):
            h.rreturn("scrub cancel")
        h.rreturn("scrub off")
        h.wait(2)


def test_126_sign_edit_wheel_and_scrub_hud_drag_lock(h):
    """Mouse wheel & scrub hotkeys keep scrubbing when a Sign Editor frame is active, and HUD stays locked during cursor drag."""
    setup_clean_env(h)
    h.rreturn("scrub on")
    h.command("fill -2 64 -2 2 64 2 minecraft:stone")
    h.command("fill -2 65 -2 2 67 2 minecraft:air")
    h.command("setblock 0 65 2 minecraft:oak_sign")
    h.tp(0.5, 65.0, 0.5)
    h.wait(4)

    try:
        h.interact(0, 65, 2)
        h.wait(4)
        ui_sign = _ui(h)
        assert ui_sign.get("sign_edit") is not None, f"Sign editor failed to open: {ui_sign}"
        h.raw_send("type ScrubSign")
        h.wait(16)
        assert _ui(h)["sign_edit"]["edit_value"] == "ScrubSign", _ui(h)

        h.raw_send("key esc tap")
        h.wait(16)
        assert _ui(h).get("sign_edit") is None, _ui(h)

        h.raw_send("key u tap")
        h.wait(2)
        h.rreturn("scrub seek_ticks -22")
        h.wait(3)
        ui_in_sign = _ui(h)
        assert ui_in_sign["scrubbing"] is True and ui_in_sign.get("sign_edit") is not None, (
            f"Expected sign_edit restored in scrub preview: {ui_in_sign}"
        )
        t_before_wheel = float(h.rreturn("scrub status")["current_time"])

        h.raw_send("scroll-at 100 100 -2")
        h.wait(2)
        t_after_back = float(h.rreturn("scrub status")["current_time"])
        assert t_after_back < t_before_wheel - 0.5, (
            f"Mouse wheel failed to rewind while sign editor was active during scrub: "
            f"before={t_before_wheel} after={t_after_back}"
        )

        h.raw_send("scroll-at 100 100 1")
        h.wait(2)
        t_after_fwd = float(h.rreturn("scrub status")["current_time"])
        assert t_after_fwd > t_after_back + 0.5, (
            f"Mouse wheel failed to advance while sign editor was active during scrub: "
            f"back={t_after_back} fwd={t_after_fwd}"
        )

        h.raw_send("type X")
        h.wait(2)
        assert _ui(h)["sign_edit"]["edit_value"] == "ScrubSign", (
            f"Typing during scrub modified sign text: {_ui(h)['sign_edit']}"
        )
        h.raw_send("key esc tap")
        h.wait(3)
        assert _ui(h)["scrubbing"] is False, "Esc failed to cancel scrub while sign_edit was shown"

        h.rreturn("scrub off")
        h.wait(2)
        h.rreturn("scrub on")
        h.wait(20)
        h.raw_send("key e tap")
        h.wait(20)
        h.raw_send("key esc tap")
        h.wait(18)

        h.raw_send("key u tap")
        h.wait(2)
        hud_play = h.rreturn("ui scrub_hud")
        assert hud_play["capsule"][3] > 30.0, f"Expected full 2-row Playing HUD initially: {hud_play}"

        h.rreturn("scrub seek_ticks -25")
        h.wait(2)
        assert _ui(h)["screen"] == "inventory"
        hud_inv_wheel = h.rreturn("ui scrub_hud")
        assert hud_inv_wheel["capsule"][3] <= 24.0, (
            f"Wheel/key scrub into Inventory must still switch to compact HUD: {hud_inv_wheel}"
        )
        h.rreturn("scrub cancel")
        h.wait(2)

        h.raw_send("key u tap")
        h.wait(2)
        hud_start = h.rreturn("ui scrub_hud")
        tr = hud_start["track"]
        tx0 = int(round(tr[0] + tr[2] * 0.92))
        tx1 = int(round(tr[0] + tr[2] * 0.52))
        ty = int(round(hud_start["track_center"][1]))
        h.raw_send(f"drag-at {tx0} {ty} {tx1} {ty}")
        h.wait(2)
        hud_after_drag = h.rreturn("ui scrub_hud")
        assert hud_after_drag.get("locked") is False, f"HUD remained locked after cursor release: {hud_after_drag}"
        assert _ui(h)["screen"] == "inventory" and hud_after_drag["capsule"][3] <= 24.0, (
            f"Expected release after drag into Inventory to settle into compact HUD: {hud_after_drag}"
        )
        h.raw_send("key esc tap")
        h.wait(2)
    finally:
        if _ui(h).get("scrubbing"):
            h.rreturn("scrub cancel")
        h.rreturn("scrub off")
        h.command("setblock 0 65 2 minecraft:air")
        h.close_screen()
        h.wait(2)


def test_131_f5_perspective_save_rollback_and_scrub(h):
    """F5 camera perspective (first-person / 3rd back / 3rd front) must save and rollback via F6/F7 RAM, disk, and Scrub."""
    setup_clean_env(h)
    try:
        for _ in range(4):
            if _ui(h)["perspective"] == 0:
                break
            h.raw_send("key f5 tap")
            h.wait(2)
        assert _ui(h)["perspective"] == 0 and _ui(h)["perspective_name"] == "first_person", _ui(h)

        h.raw_send("key f5 tap")
        h.wait(2)
        assert _ui(h)["perspective"] == 1 and _ui(h)["perspective_name"] == "third_person_back", _ui(h)
        h.rreturn("save persp_t1")

        h.raw_send("key f5 tap")
        h.wait(2)
        assert _ui(h)["perspective"] == 2 and _ui(h)["perspective_name"] == "third_person_front", _ui(h)
        h.rreturn("save persp_t2")

        h.raw_send("key f5 tap")
        h.wait(2)
        assert _ui(h)["perspective"] == 0

        h.rreturn("load persp_t1")
        h.wait(2)
        assert _ui(h)["perspective"] == 1, f"Expected 3rd person back after RAM load: {_ui(h)}"

        h.rreturn("purge_memory")
        h.wait(2)
        h.rreturn("load persp_t2")
        h.wait(2)
        assert _ui(h)["perspective"] == 2, f"Expected 3rd person front after disk load: {_ui(h)}"

        h.raw_send("key f5 tap")
        h.wait(2)
        assert _ui(h)["perspective"] == 0
        h.rreturn("scrub on")
        t0_start = _tick(h)
        h.wait(18)
        t0_end = _tick(h)
        h.raw_send("key f5 tap")
        h.wait(4)
        assert _ui(h)["perspective"] == 1
        t1_start = _tick(h)
        h.wait(18)
        t1_end = _tick(h)
        h.raw_send("key f5 tap")
        h.wait(4)
        assert _ui(h)["perspective"] == 2
        h.wait(14)

        t0_mid = (t0_start + t0_end) // 2
        t1_mid = (t1_start + t1_end) // 2

        h.raw_send("key u tap")
        h.wait(2)
        assert _ui(h)["scrubbing"] is True and _ui(h)["perspective"] == 2

        _scrub_seek_to_tick(h, t1_mid)
        h.wait(2)
        assert _ui(h)["perspective"] == 1, f"Scrub preview did not restore perspective 1: {_ui(h)}"

        _scrub_seek_to_tick(h, t0_mid)
        h.wait(2)
        assert _ui(h)["perspective"] == 0, f"Scrub preview did not restore perspective 0: {_ui(h)}"

        h.raw_send("key esc tap")
        h.wait(2)
        assert _ui(h)["scrubbing"] is False and _ui(h)["perspective"] == 2, (
            f"Scrub cancel failed to restore anchor perspective 2: {_ui(h)}"
        )

        h.raw_send("key u tap")
        h.wait(2)
        _scrub_seek_to_tick(h, t1_mid)
        h.wait(2)
        assert _ui(h)["perspective"] == 1
        h.raw_send("key enter tap")
        h.wait(4)
        assert _ui(h)["scrubbing"] is False and _ui(h)["perspective"] == 1, (
            f"Scrub commit did not keep perspective 1: {_ui(h)}"
        )
    finally:
        if _ui(h).get("scrubbing"):
            h.rreturn("scrub cancel")
        h.rreturn("scrub off")
        for _ in range(4):
            if _ui(h)["perspective"] == 0:
                break
            h.raw_send("key f5 tap")
            h.wait(2)


def test_132_creative_hotbar_direct_place_clears_hand_on_scrub(h):
    """Item placed directly from creative menu into active hotbar slot must clear from visible hand on scrub."""
    setup_clean_env(h)

    def _wait_creative_tab(tab_id="minecraft:colored_blocks"):
        for _ in range(25):
            ui_st = _ui(h)
            if ui_st.get("screen") == "creative" and tab_id in ui_st.get("creative_tabs", {}):
                return ui_st
            h.wait(1)
        raise AssertionError(f"Creative tab '{tab_id}' did not appear: {_ui(h)}")

    try:
        h.command("gamemode creative")
        h.command("clear @s")
        h.select_slot(0)
        for _ in range(15):
            ui_init = _ui(h)
            if ui_init.get("creative") and ui_init.get("visible_main_hand") is None:
                break
            h.wait(1)
        assert _ui(h)["visible_main_hand"] is None, f"Expected empty hand initially: {_ui(h)}"

        h.rreturn("scrub on")
        h.wait(14)
        empty1_tick = _tick(h)
        h.wait(4)

        h.raw_send("key e tap")
        ui_tabs = _wait_creative_tab("minecraft:colored_blocks")
        cb_pos = ui_tabs["creative_tabs"]["minecraft:colored_blocks"]
        h.raw_send(f"click-at {cb_pos[0]} {cb_pos[1]}")
        h.wait(2)
        slot0 = _ui(h)["creative_slot0"]
        h.raw_send(f"click-at {slot0[0]} {slot0[1]}")
        h.wait(2)
        picked = _ui(h)["carried"]
        assert picked is not None, f"Failed to pick item in creative menu: {_ui(h)}"

        scr = h.screen()
        hotbar0_rect = None
        for sl in scr.get("slots", []):
            if sl.get("slot") == 0 and isinstance(sl.get("rect"), list) and len(sl["rect"]) == 4:
                hotbar0_rect = sl["rect"]
                break
        if hotbar0_rect is not None:
            hx = int(round(hotbar0_rect[0] + hotbar0_rect[2] * 0.5))
            hy = int(round(hotbar0_rect[1] + hotbar0_rect[3] * 0.5))
            h.raw_send(f"click-at {hx} {hy}")
        else:
            h.click_slot(0)
        h.wait(8)

        h.raw_send("key esc tap")
        h.wait(10)
        ui_held = _ui(h)
        assert ui_held["visible_main_hand"] is not None, (
            f"Expected placed creative item in visible_main_hand: {ui_held}"
        )
        held1_tick = _tick(h)
        h.wait(4)

        h.raw_send("key u tap")
        h.wait(2)
        _scrub_seek_to_tick(h, empty1_tick)
        h.wait(2)

        ui_prev = _ui(h)
        assert ui_prev["scrubbing"] is True
        assert ui_prev["visible_main_hand"] is None, (
            f"Creative hotbar item remained in visible hand during scrub preview! {ui_prev}"
        )
        inv_prev = h.inventory().get("hotbar", [])
        assert inv_prev and inv_prev[0]["item"] is None, f"Hotbar slot 0 not empty on scrub preview: {inv_prev}"

        _scrub_seek_to_tick(h, held1_tick)
        h.wait(2)
        assert _ui(h)["visible_main_hand"] is not None, (
            f"Scrub forward failed to restore creative hand item: {_ui(h)}"
        )

        _scrub_seek_to_tick(h, empty1_tick)
        h.wait(2)
        assert _ui(h)["visible_main_hand"] is None
        h.raw_send("key enter tap")
        h.wait(8)
        ui_comm = _ui(h)
        assert ui_comm["scrubbing"] is False
        assert ui_comm["visible_main_hand"] is None, (
            f"Creative item returned or stayed in visible hand after scrub commit! {ui_comm}"
        )
        inv_comm = h.inventory().get("hotbar", [])
        assert inv_comm and inv_comm[0]["item"] is None, f"Hotbar slot 0 refilled after commit: {inv_comm}"

        h.rreturn("scrub off")
        h.wait(2)
        h.command("clear @s")
        h.select_slot(0)
        h.wait(2)
        h.rreturn("scrub on")
        h.wait(14)
        empty2_tick = _tick(h)
        h.wait(4)
        h.raw_send("key e tap")
        cb_pos = _wait_creative_tab("minecraft:colored_blocks")["creative_tabs"]["minecraft:colored_blocks"]
        h.raw_send(f"click-at {cb_pos[0]} {cb_pos[1]}")
        h.wait(2)
        slot0 = _ui(h)["creative_slot0"]
        h.raw_send(f"click-at {slot0[0]} {slot0[1]}")
        h.wait(2)
        h.click_slot(0)
        h.wait(8)
        assert _ui(h)["visible_main_hand"] is not None, f"Expected visible hand filled inside Creative: {_ui(h)}"

        h.raw_send("key u tap")
        h.wait(2)
        _scrub_seek_to_tick(h, empty2_tick)
        h.wait(2)
        assert _ui(h)["visible_main_hand"] is None, (
            f"Inside-creative scrub preview kept item in hand! {_ui(h)}"
        )
        h.raw_send("key enter tap")
        h.wait(6)
        assert _ui(h)["scrubbing"] is False
        assert _ui(h)["visible_main_hand"] is None, (
            f"Inside-creative scrub commit left item in visible hand! {_ui(h)}"
        )
        inv_b = h.inventory().get("hotbar", [])
        assert inv_b and inv_b[0]["item"] is None, inv_b
    finally:
        if _ui(h).get("scrubbing"):
            h.rreturn("scrub cancel")
        h.rreturn("scrub off")
        h.close_screen()
        h.command("clear @s")
        h.command("gamemode survival")
        h.wait(2)


def test_133_virtual_cursor_scrub_and_commit_warp(h):
    """During scrub virtual cursor drives slot/item/tab highlight and carried item position, and on commit snaps carried item to real cursor."""
    setup_clean_env(h)
    try:
        h.command("gamemode creative")
        h.rreturn("scrub on")
        h.wait(6)

        h.raw_send("key e tap")
        h.wait(3)
        ui_open = _ui(h)
        cb_pos = ui_open["creative_tabs"]["minecraft:colored_blocks"]
        tab_x, tab_y = int(round(cb_pos[0])), int(round(cb_pos[1]))
        h.raw_send(f"click-at {tab_x} {tab_y}")
        h.wait(2)
        slot0 = _ui(h)["creative_slot0"]
        cx1, cy1 = int(round(slot0[0])), int(round(slot0[1]))
        h.raw_send(f"click-at {cx1} {cy1}")
        h.wait(2)
        t1_start = _tick(h)
        h.wait(14)
        t1_end = _tick(h)
        ui_t1 = _ui(h)
        assert abs(ui_t1["cursor"][0] - cx1) <= 2.0 and abs(ui_t1["cursor"][1] - cy1) <= 2.0, ui_t1
        expected_slot_t1 = ui_t1.get("hovered_slot")
        expected_item_t1 = ui_t1.get("hovered_item")
        expected_carried_t1 = ui_t1.get("carried")
        assert expected_slot_t1 == 900 and expected_item_t1 is not None, (
            f"Expected slot 900 hovered at T1: {ui_t1}"
        )
        assert expected_carried_t1 == expected_item_t1, (
            f"Expected carried item {expected_item_t1} at T1: {ui_t1}"
        )

        cx2, cy2 = cx1 + 18, cy1
        h.raw_send(f"scroll-at {cx2} {cy2} 0")
        h.wait(16)
        ui_t2 = _ui(h)
        assert abs(ui_t2["cursor"][0] - cx2) <= 2.0 and abs(ui_t2["cursor"][1] - cy2) <= 2.0, ui_t2
        expected_slot_t2 = ui_t2.get("hovered_slot")
        assert expected_slot_t2 == 901 and expected_slot_t2 != expected_slot_t1, (
            f"Expected slot 901 hovered at T2 (away from screen center): {ui_t2}"
        )
        assert ui_t2.get("hovered_item") != expected_item_t1, (
            f"Expected different hovered item at T2: {ui_t2}"
        )

        t1_mid = (t1_start + t1_end) // 2
        h.raw_send("key u tap")
        h.wait(2)
        _scrub_seek_to_tick(h, t1_mid)
        h.wait(2)

        ui_prev = _ui(h)
        assert ui_prev["scrubbing"] is True
        vc = ui_prev.get("virtual_cursor")
        eff = ui_prev.get("effective_cursor")
        real_c = ui_prev.get("cursor")
        assert isinstance(vc, list) and len(vc) == 2, f"Expected virtual_cursor during scrub: {ui_prev}"
        assert abs(vc[0] - cx1) <= 3.0 and abs(vc[1] - cy1) <= 3.0, (
            f"Virtual cursor mismatch: expected ~({cx1}, {cy1}), got {vc}"
        )
        assert isinstance(eff, list) and abs(eff[0] - cx1) <= 3.0 and abs(eff[1] - cy1) <= 3.0, (
            f"Effective UI cursor did not follow virtual cursor: {ui_prev}"
        )
        assert abs(real_c[0] - cx2) <= 3.0 and abs(real_c[1] - cy2) <= 3.0, (
            f"Real cursor should stay at ({cx2}, {cy2}) while virtual cursor is at ({cx1}, {cy1}): {ui_prev}"
        )
        assert ui_prev.get("hovered_slot") == expected_slot_t1, (
            f"Slot highlight stayed on real cursor instead of virtual cursor! expected {expected_slot_t1}, got {ui_prev}"
        )
        assert ui_prev.get("hovered_item") == expected_item_t1, (
            f"Hovered item stayed on real cursor instead of virtual cursor! expected {expected_item_t1}, got {ui_prev}"
        )
        assert ui_prev.get("carried") == expected_carried_t1, (
            f"Carried item on virtual cursor mismatch: {ui_prev}"
        )

        h.raw_send("key enter tap")
        h.wait(4)

        ui_done = _ui(h)
        assert ui_done["scrubbing"] is False, f"Enter did not commit scrub: {ui_done}"
        assert ui_done.get("virtual_cursor") is None, f"Virtual cursor stayed active after commit: {ui_done}"
        assert ui_done["pointer_captured"] is False, ui_done
        cur = ui_done["cursor"]
        eff_done = ui_done["effective_cursor"]
        assert abs(cur[0] - cx2) <= 3.0 and abs(cur[1] - cy2) <= 3.0, (
            f"Real cursor should remain at real position ({cx2}, {cy2}) on commit! got {cur}"
        )
        assert abs(eff_done[0] - cx2) <= 3.0 and abs(eff_done[1] - cy2) <= 3.0, (
            f"Effective cursor did not snap back to real cursor ({cx2}, {cy2}) on commit! got {eff_done}"
        )
        assert ui_done.get("carried") == expected_carried_t1, (
            f"Carried item lost on commit: {ui_done}"
        )
        assert ui_done.get("hovered_slot") == expected_slot_t2, (
            f"Committed focus did not snap to real cursor slot {expected_slot_t2}: {ui_done}"
        )
    finally:
        if _ui(h).get("scrubbing"):
            h.rreturn("scrub cancel")
        h.rreturn("scrub off")
        h.close_screen()
        h.command("clear @s")
        h.command("gamemode survival")
        h.wait(2)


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


def _ensure_creative_flight(h, keep_pos=None):
    for _ in range(3):
        if h.state().get("player", {}).get("flying"):
            return True
        h.raw_send("key space down")
        h.wait(1)
        h.raw_send("key space up")
        h.wait(1)
        h.raw_send("key space down")
        h.wait(1)
        h.raw_send("key space up")
        h.wait(1)
    if not h.state().get("player", {}).get("flying"):
        # At 10 ticks/frame on software Vulkan, wait(1) exceeds the 7-tick
        # double-tap window; spectator->creative in mid-air preserves flying=True
        # on Horizon's server abilities check once server position is above ground.
        if keep_pos is not None:
            h.tp(keep_pos[0], keep_pos[1], keep_pos[2])
            h.wait(3)
        h.command("gamemode spectator")
        for _ in range(15):
            st_sp = h.state()
            if st_sp.get("gamemode") == "spectator" and st_sp.get("player", {}).get("flying"):
                break
            h.wait(1)
        h.command("gamemode creative")
        for _ in range(15):
            st_f = h.state()
            if st_f.get("gamemode") == "creative" and st_f.get("player", {}).get("flying"):
                return True
            h.wait(1)
    return bool(h.state().get("player", {}).get("flying"))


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

        # 4) F6 checkpoint inside Trading -> close/clear/purge_memory -> F7 disk rollback
        assert slots_after_commit_trade.get(650, {}).get("item") == "minecraft:bread", (
            f"Second bread trade output missing before F6: {slots_after_commit_trade.get(650)}"
        )
        h.raw_send("key f6 tap")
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

        h.raw_send("key key.keyboard.f7 tap")
        h.wait(5)
        ui_f7 = _ui(h)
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
