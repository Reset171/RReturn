"""UI chat history, sign editor, F5 perspective, hotbar, and virtual cursor scrub tests."""

from .. import setup_clean_env
from ..helpers import _scrub_seek_to_tick, _ui, _tick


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
    h.rreturn("scrub clear")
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
        h.rreturn("scrub clear")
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
