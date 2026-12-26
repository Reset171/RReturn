"""Tests 105, 106, 111, 115, 118, 127: RReturn Settings UI, Dev Mode Chat Filtering, Logs & Player Overrides."""

import json
import tempfile
import time
from pathlib import Path
from tools.e2e.rreturn_harness import default_saves_dir
from .. import setup_clean_env


def _global_settings_path(h):
    instance_dir = (default_saves_dir(h.instance) / h.world).parent.parent
    return instance_dir / "config" / "rreturn.json"


def _world_settings_path(h):
    return default_saves_dir(h.instance) / h.world / "rreturn" / "settings.json"


def test_105_dev_mode_chat_filtering(h):
    setup_clean_env(h)

    res_on = h.command("rreturn status")
    assert len(res_on.get("chat", [])) > 0, f"Expected chat messages when dev mode is ON: {res_on}"

    res_dev_off = h.command("rreturn dev off")
    chat_off = res_dev_off.get("chat", [])
    assert len(chat_off) > 0, f"Expected dev toggle response in chat: {res_dev_off}"
    assert "off" in chat_off[0].lower() or "выкл" in chat_off[0].lower(), f"Unexpected dev off message: {chat_off}"

    res_silent_status = h.command("rreturn status")
    chat_after_status = res_silent_status.get("chat", [])
    assert chat_after_status == chat_off, (
        f"New chat message was added while dev mode was OFF: {chat_after_status}"
    )

    res_silent_save = h.command("rreturn set")
    chat_after_save = res_silent_save.get("chat", [])
    assert chat_after_save == chat_off, (
        f"Save message was added to chat while dev mode was OFF: {chat_after_save}"
    )

    res_silent_scrub = h.command("rreturn scrub status")
    chat_after_scrub = res_silent_scrub.get("chat", [])
    assert chat_after_scrub == chat_off, (
        f"Scrub status was added to chat while dev mode was OFF: {chat_after_scrub}"
    )

    res_dev_on = h.command("rreturn dev on")
    chat_on = res_dev_on.get("chat", [])
    assert len(chat_on) > 0, f"Expected dev toggle response in chat: {res_dev_on}"
    assert "on" in chat_on[0].lower() or "вкл" in chat_on[0].lower(), f"Unexpected dev on message: {chat_on}"

    res_after = h.command("rreturn status")
    assert len(res_after.get("chat", [])) > 0, f"Expected chat output after reenabling dev mode: {res_after}"


def test_106_logs_directory_structure(h):
    setup_clean_env(h)

    world_dir = default_saves_dir(h.instance) / h.world
    instance_dir = world_dir.parent.parent

    world_old_log = world_dir / "rreturn" / "benchmark.log"
    if world_old_log.exists():
        try:
            world_old_log.unlink()
        except Exception:
            pass
    instance_old_log = instance_dir / "logs" / "rreturn.log"
    if instance_old_log.exists():
        try:
            instance_old_log.unlink()
        except Exception:
            pass

    h.rreturn("set")
    h.wait(4)

    world_new_log = world_dir / "logs" / "rreturn" / "benchmark.log"
    assert world_new_log.exists(), f"Expected world log at {world_new_log}, but it was not found"
    assert not world_old_log.exists(), f"Old world log at {world_old_log} should NOT exist"

    if (instance_dir / "logs").is_dir():
        instance_new_log = instance_dir / "logs" / "rreturn" / "rreturn.log"
        assert instance_new_log.exists(), f"Expected instance log at {instance_new_log}, but it was not found"
        assert not instance_old_log.exists(), f"Old instance log at {instance_old_log} should NOT exist"


def test_111_settings_ui_toggles_search_and_persistence(h):
    setup_clean_env(h)
    global_cfg_path = _global_settings_path(h)
    global_before = global_cfg_path.read_text(encoding="utf-8") if global_cfg_path.is_file() else None
    h.rreturn("policy reset")
    h.rreturn("scrub policy reset")
    h.rreturn("player reset @s")
    h.rreturn("anchor clear")
    h.wait(2)

    h.raw_send("key m tap")
    h.wait(2)
    assert h.screen().get("screen") == "mod", f"Expected M keybind to open mod screen, got: {h.screen()}"
    h.raw_send("key esc tap")
    h.wait(2)
    assert h.screen().get("screen") == "playing", f"Expected Esc to close mod screen, got: {h.screen()}"

    h.rreturn("settings")
    h.wait(2)
    assert h.screen().get("screen") == "mod", f"Expected /rreturn settings to open mod screen, got: {h.screen()}"

    try:
        def ui_pt(tag):
            controls = h.rreturn("ui bounds").get("controls", {})
            assert tag in controls, f"UI control '{tag}' not visible in {sorted(controls.keys())}"
            return controls[tag]

        sx, sy = ui_pt("search")
        h.raw_send(f"click-at {sx} {sy}")
        h.wait(1)
        h.raw_send("type world_weather")
        h.wait(2)

        wx, wy = ui_pt("opt.world_weather")
        h.raw_send(f"click-at {wx} {wy}")
        h.wait(2)

        pol_rb = h.rreturn("policy get")
        pol_sc = h.rreturn("scrub policy get")
        assert pol_rb.get("world_weather") is False, f"Rollback world_weather not toggled: {pol_rb}"
        assert pol_sc.get("world_weather") is True, f"Scrub policy leaked from rollback toggle: {pol_sc}"

        cx, cy = ui_pt("clear_search")
        h.raw_send(f"click-at {cx} {cy}")
        h.wait(1)
        h.raw_send("type player_position")
        h.wait(2)
        spx, spy = ui_pt("opt.scrub.player_position")
        h.raw_send(f"click-at {spx} {spy}")
        h.wait(2)

        pol_sc_after = h.rreturn("scrub policy get")
        pol_rb_after = h.rreturn("policy get")
        assert pol_sc_after.get("player_position") is False, f"Scrub player_position not toggled: {pol_sc_after}"
        assert pol_rb_after.get("player_position") is True, f"Rollback player_position unexpectedly changed: {pol_rb_after}"

        rpx, rpy = ui_pt("opt.player_position")
        h.raw_send(f"click-at {rpx} {rpy}")
        h.wait(2)
        assert h.rreturn("policy get").get("player_position") is False

        ax, ay = ui_pt("tab.players")
        h.raw_send(f"click-at {ax} {ay}")
        h.wait(2)
        px, py = ui_pt("pin.0")
        h.raw_send(f"click-at {px} {py}")
        h.wait(2)
    finally:
        if h.screen().get("screen") == "mod":
            h.raw_send("key esc tap")
            h.wait(2)
    assert h.screen().get("screen") == "playing"

    cfg_path = _world_settings_path(h)
    assert cfg_path.is_file(), f"Expected persistent world settings at {cfg_path}"
    saved_cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
    assert saved_cfg["checkpointPolicy"]["rollback"]["world"]["weather"] is False
    assert saved_cfg["checkpointPolicy"]["rollback"]["players"]["position"] is False
    assert saved_cfg["scrub"]["policy"]["world"]["weather"] is True
    assert saved_cfg["scrub"]["policy"]["players"]["position"] is False
    assert len(saved_cfg["anchor"]["pinned"]) >= 1, f"Expected pinned player in config: {saved_cfg['anchor']}"
    global_after = global_cfg_path.read_text(encoding="utf-8") if global_cfg_path.is_file() else None
    assert global_after == global_before, "In-world K menu edits must not overwrite global config/rreturn.json"

    h.tp(0.5, 65.0, 0.5)
    h.command("weather clear")
    h.command("setblock 0 65 3 minecraft:air")
    h.wait(3)
    h.rreturn("set")
    h.wait(3)

    h.command("weather thunder")
    h.command("setblock 0 65 3 minecraft:gold_block")
    h.tp(24.5, 65.0, 24.5)
    pos_before = [0.0, 0.0, 0.0]
    for _ in range(10):
        h.wait(2)
        st_before = h.state()
        pos_before = st_before.get("player", {}).get("position", [0.0, 0.0, 0.0])
        if (
            st_before.get("weather", {}).get("thundering", False)
            and abs(pos_before[0] - 24.5) < 1.5
            and abs(pos_before[2] - 24.5) < 1.5
        ):
            break
    assert h.state().get("weather", {}).get("thundering", False), "Weather did not switch to thunder"
    assert abs(pos_before[0] - 24.5) < 1.5 and abs(pos_before[2] - 24.5) < 1.5, (
        f"Player did not finish teleporting to (24.5, 24.5) before load: {pos_before}"
    )

    h.rreturn("load")
    h.wait(6)

    assert h.block(0, 65, 3).get("block") == "minecraft:air", "Blocks policy was enabled and must rewind"
    assert h.state().get("weather", {}).get("thundering", False), (
        f"Weather rolled back despite world_weather=false: {h.state().get('weather')}"
    )
    pos_after = h.state().get("player", {}).get("position", [0.0, 0.0, 0.0])
    assert abs(pos_after[0] - 24.5) < 1.5 and abs(pos_after[2] - 24.5) < 1.5, (
        f"Player position rolled back despite player_position=false: {pos_after}"
    )

    h.rreturn("policy reset")
    h.rreturn("scrub policy reset")
    h.rreturn("anchor clear")
    h.command("weather clear")
    h.tp(0.5, 65.0, 0.5)
    h.wait(3)


def test_115_rreturn_menu_icons_and_per_player_overrides(h):
    """RReturn Menu quick-jump icon buttons, Players tab, and 3-state (Global/Yes/No) per-player rollback & scrub overrides."""
    setup_clean_env(h)
    global_cfg_path = _global_settings_path(h)
    global_before = global_cfg_path.read_text(encoding="utf-8") if global_cfg_path.is_file() else None
    h.rreturn("policy reset")
    h.rreturn("scrub policy reset")
    h.rreturn("player reset all both")
    h.rreturn("anchor clear")
    h.rreturn("autosave adaptive")
    h.rreturn("autosave off")
    h.rreturn("scrub off")
    h.wait(2)

    scratch_dir = Path(tempfile.gettempdir()) / "rreturn_e2e_screenshots"
    scratch_dir.mkdir(parents=True, exist_ok=True)

    def ui_bounds():
        res = h.rreturn("ui bounds")
        assert isinstance(res, dict) and "controls" in res, f"Expected UI bounds dict: {res}"
        return res

    def ui_pt(tag):
        controls = ui_bounds()["controls"]
        assert tag in controls, f"Missing UI hit control '{tag}' in {sorted(controls.keys())}"
        return controls[tag]

    try:
        h.rreturn("menu rollback")
        h.wait(2)
        assert h.screen().get("screen") == "mod"
        b0 = ui_bounds()
        assert b0["active_tab"] == "rollback", b0
        for gone in ("menu.save_now", "menu.load_now", "menu.toggle_scrub", "save_now", "load_now"):
            assert gone not in b0["controls"], f"Removed control '{gone}' still present: {b0['controls'].keys()}"
        assert "opt.death_rollback" in b0["controls"]
        assert "opt.auto_save" in b0["controls"]
        assert h.rreturn("json").get("death_rollback") is True
        dx0, dy0 = ui_pt("opt.death_rollback")
        h.raw_send(f"click-at {dx0} {dy0}")
        h.wait(2)
        assert h.rreturn("json").get("death_rollback") is False
        h.raw_send(f"click-at {dx0} {dy0}")
        h.wait(2)
        assert h.rreturn("json").get("death_rollback") is True
        assert "slider.fixed_interval_sec" not in b0["controls"], (
            f"Autosave sliders should stay hidden while auto_save is OFF: {b0['controls'].keys()}"
        )

        ax, ay = ui_pt("opt.auto_save")
        h.raw_send(f"click-at {ax} {ay}")
        h.wait(2)
        b_adap = ui_bounds()
        assert "slider.adaptive_interval_sec" in b_adap["controls"], (
            f"Expected Adaptive top slider after enabling auto_save: {sorted(b_adap['controls'].keys())}"
        )
        assert "slider.fixed_interval_sec" not in b_adap["controls"], b_adap["controls"].keys()
        assert "slider.random_min_sec" not in b_adap["controls"], b_adap["controls"].keys()
        h.raw_send(f"screenshot {scratch_dir / 'menu_rollback.png'}")
        h.wait(1)

        fmx, fmy = ui_pt("autosave.mode.fixed")
        h.raw_send(f"click-at {fmx} {fmy}")
        h.wait(2)
        b_fixed = ui_bounds()
        assert "slider.fixed_interval_sec" in b_fixed["controls"], b_fixed["controls"].keys()
        assert "slider.adaptive_interval_sec" not in b_fixed["controls"], b_fixed["controls"].keys()

        rmx, rmy = ui_pt("autosave.mode.random")
        h.raw_send(f"click-at {rmx} {rmy}")
        h.wait(2)
        b_rand = ui_bounds()
        assert "slider.random_min_sec" in b_rand["controls"], (
            f"Expected Random top slider: {sorted(b_rand['controls'].keys())}"
        )
        assert "slider.fixed_interval_sec" not in b_rand["controls"], b_rand["controls"].keys()

        sys_x, sys_y = ui_pt("tab.system")
        h.raw_send(f"click-at {sys_x} {sys_y}")
        h.wait(2)
        b_sys = ui_bounds()
        assert b_sys["active_tab"] == "system", b_sys
        assert not any(k.startswith("jump.") for k in b_sys["controls"]), (
            f"System tab should not show quick-jump icons: {b_sys['controls'].keys()}"
        )
        hotkeys = b_sys.get("hotkeys", {})
        assert set(hotkeys.keys()) == {"scrub", "save", "load", "settings_menu"}, f"Unexpected hotkeys: {hotkeys}"
        assert "anchor_menu" not in hotkeys, hotkeys
        assert hotkeys == {"scrub": "U", "save": "F7", "load": "F8", "settings_menu": "M"}, hotkeys

        assert h.rreturn("policy get").get("reset_new_player_inventory") is True
        rb_x, rb_y = ui_pt("tab.rollback")
        h.raw_send(f"click-at {rb_x} {rb_y}")
        h.wait(2)

        sx0, sy0 = ui_pt("search")
        h.raw_send(f"click-at {sx0} {sy0}")
        h.wait(1)
        h.raw_send("type reset_new_player_inventory")
        h.wait(2)
        b_srch = ui_bounds()
        assert "opt.reset_new_player_inventory" in b_srch["controls"], b_srch["controls"]
        cx0, cy0 = ui_pt("clear_search")
        h.raw_send(f"click-at {cx0} {cy0}")
        h.wait(2)
        assert h.screen().get("screen") == "mod"

        jx, jy = ui_pt("jump.rb_player")
        h.raw_send(f"click-at {jx} {jy}")
        h.wait(3)
        b_jump = ui_bounds()
        assert b_jump["scroll_y"] > 50.0, f"Quick-jump icon did not scroll to Player section: {b_jump}"
        assert "opt.player_position" in b_jump["controls"], b_jump["controls"]

        px, py = ui_pt("jump.open_players")
        h.raw_send(f"click-at {px} {py}")
        h.wait(3)
        b_pl = ui_bounds()
        assert b_pl["active_tab"] == "players", f"Expected transition to players tab: {b_pl}"
        assert b_pl["selected_player"] is not None, f"Expected auto-selected player: {b_pl}"
        assert "p_rule.player_position.global" in b_pl["controls"], b_pl["controls"]
        assert "p_rule.player_position.allow" in b_pl["controls"]
        assert "p_rule.player_position.deny" in b_pl["controls"]
        assert not any(k.startswith("jump.players") for k in b_pl["controls"]), b_pl["controls"]
        h.raw_send(f"screenshot {scratch_dir / 'menu_players.png'}")
        h.wait(1)

        dx, dy = ui_pt("p_rule.player_position.deny")
        h.raw_send(f"click-at {dx} {dy}")
        h.wait(2)
        assert h.rreturn("policy get").get("player_position") is True, "Global policy must remain True"
        p_info_rb = h.rreturn("player get @s rollback")
        assert p_info_rb["data"]["overrides"]["player_position"] is False
        assert p_info_rb["data"]["effective"]["player_position"] is False

        sx, sy = ui_pt("p_scope.scrub")
        h.raw_send(f"click-at {sx} {sy}")
        h.wait(2)
        sdx, sdy = ui_pt("p_rule.player_position.deny")
        h.raw_send(f"click-at {sdx} {sdy}")
        h.wait(2)
        assert h.rreturn("scrub policy get").get("player_position") is True, "Global scrub policy must remain True"
        p_info_sc = h.rreturn("player get @s scrub")
        assert p_info_sc["data"]["overrides"]["player_position"] is False

        sc_x, sc_y = ui_pt("tab.scrub")
        h.raw_send(f"click-at {sc_x} {sc_y}")
        h.wait(2)
        tsx, tsy = ui_pt("opt.scrub_enabled")
        h.raw_send(f"click-at {tsx} {tsy}")
        h.wait(2)
        rbx, rby = ui_pt("tab.rollback")
        h.raw_send(f"click-at {rbx} {rby}")
        h.wait(2)
        asx, asy = ui_pt("opt.auto_save")
        h.raw_send(f"click-at {asx} {asy}")
        h.wait(2)

        h.raw_send("key esc tap")
        h.wait(2)
        assert h.screen().get("screen") == "playing"

        cfg_path = _world_settings_path(h)
        cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
        po = cfg.get("playerOverrides", {})
        assert len(po) == 1, f"Expected 1 player override profile in world settings: {cfg}"
        only_prof = next(iter(po.values()))
        assert only_prof["rollback"].get("player_position") is False
        assert only_prof["scrub"].get("player_position") is False
        global_after = global_cfg_path.read_text(encoding="utf-8") if global_cfg_path.is_file() else None
        assert global_after == global_before, "Per-player world edits must not mutate config/rreturn.json"

        h.tp(0.5, 65.0, 0.5)
        h.command("clear @s")
        h.command("give @s minecraft:apple 3")
        h.command("setblock 0 65 4 minecraft:air")
        h.wait(3)
        h.rreturn("set")
        h.wait(3)

        h.command("setblock 0 65 4 minecraft:emerald_block")
        h.command("clear @s")
        h.tp(22.5, 65.0, 22.5)
        h.wait(3)

        h.rreturn("load")
        h.wait(5)
        assert h.block(0, 65, 4).get("block") == "minecraft:air", "Blocks must rewind even when player_position is denied"
        assert h.inventory().get("counts", {}).get("minecraft:apple") == 3, "Inventory must rewind when only position is denied"
        pos_rb = h.state()["player"]["position"]
        assert abs(pos_rb[0] - 22.5) < 1.5 and abs(pos_rb[2] - 22.5) < 1.5, (
            f"Player position rewound despite per-player Deny override: {pos_rb}"
        )

        h.rreturn("policy set player_position false")
        h.rreturn("player set @s player_position true rollback")
        h.wait(2)
        h.rreturn("load")
        h.wait(5)
        pos_allow = h.state()["player"]["position"]
        assert abs(pos_allow[0] - 0.5) < 1.5 and abs(pos_allow[2] - 0.5) < 1.5, (
            f"Per-player Allow override did not beat Global=false: {pos_allow}"
        )

        h.rreturn("policy reset")
        h.command("setblock 0 65 4 minecraft:air")
        h.tp(0.5, 65.0, 0.5)
        h.wait(20)
        h.command("setblock 0 65 4 minecraft:gold_block")
        h.tp(18.5, 65.0, 18.5)
        h.wait(4)
        assert h.block(0, 65, 4).get("block") == "minecraft:gold_block"

        h.rreturn("scrub rewind 0.9")
        h.wait(4)
        assert h.block(0, 65, 4).get("block") == "minecraft:air", "Scrub must rewind blocks"
        pos_sc = h.state()["player"]["position"]
        assert abs(pos_sc[0] - 18.5) < 1.5 and abs(pos_sc[2] - 18.5) < 1.5, (
            f"Scrub rewound position despite per-player scrub Deny override: {pos_sc}"
        )

        h.rreturn("menu players")
        h.wait(2)
        rbx, rby = ui_pt("p_scope.rollback")
        h.raw_send(f"click-at {rbx} {rby}")
        h.wait(2)
        rx, ry = ui_pt("player.reset_rules")
        h.raw_send(f"click-at {rx} {ry}")
        h.wait(2)
        sx, sy = ui_pt("p_scope.scrub")
        h.raw_send(f"click-at {sx} {sy}")
        h.wait(2)
        rx2, ry2 = ui_pt("player.reset_rules")
        h.raw_send(f"click-at {rx2} {ry2}")
        h.wait(2)
        h.raw_send("key esc tap")
        h.wait(2)

        cfg2 = json.loads(cfg_path.read_text(encoding="utf-8"))
        assert cfg2.get("playerOverrides", {}) == {}, f"Expected empty playerOverrides after reset: {cfg2}"
        assert cfg2.get("death_rollback") is True, cfg2

        mode_before = h.rreturn("json").get("anchor_mode")
        h.raw_send("key key.keyboard.f9 tap")
        h.wait(3)
        assert h.rreturn("json").get("anchor_mode") == mode_before, "F9 unexpectedly changed anchor_mode!"
    finally:
        if h.screen().get("screen") == "mod":
            h.raw_send("key esc tap")
            h.wait(2)
        h.rreturn("death on")
        h.rreturn("scrub off")
        h.rreturn("autosave adaptive")
        h.rreturn("autosave off")
        h.rreturn("policy reset")
        h.rreturn("scrub policy reset")
        h.rreturn("player reset all both")
        h.rreturn("anchor clear")
        h.command("setblock 0 65 4 minecraft:air")
        h.command("clear @s")
        h.tp(0.5, 65.0, 0.5)
        h.wait(2)


def test_118_mods_global_vs_world_settings(h):
    """Mods -> Config opens custom dark Global UI for new worlds, isolated from current-world K menu settings."""
    setup_clean_env(h)
    h.rreturn("death on")
    h.rreturn("scrub off")
    h.rreturn("policy reset")
    h.rreturn("scrub policy reset")
    h.rreturn("autosave adaptive")
    h.rreturn("autosave off")
    h.wait(2)

    orig_world = h.world
    global_cfg_path = _global_settings_path(h)
    world_a_cfg_path = _world_settings_path(h)
    backup_global = global_cfg_path.read_text(encoding="utf-8") if global_cfg_path.is_file() else None
    global_cfg_path.unlink(missing_ok=True)

    scratch_dir = Path(tempfile.gettempdir()) / "rreturn_e2e_screenshots"
    scratch_dir.mkdir(parents=True, exist_ok=True)

    def ui_bounds():
        res = h.rreturn("ui bounds")
        assert isinstance(res, dict) and "controls" in res, f"Expected ui bounds dict: {res}"
        return res

    def ui_pt(tag):
        controls = ui_bounds()["controls"]
        assert tag in controls, f"Missing UI hit control '{tag}' in {sorted(controls.keys())}"
        return controls[tag]

    def open_rreturn_from_mods_page(on_title=False):
        btns = h.screen().get("buttons", [])
        open_btn = next((b for b in btns if b.get("label") in ("Open Mods Folder", "Открыть папку модов")), None)
        back_btn = next((b for b in btns if b.get("label") in ("Back", "Назад")), None)
        if open_btn and back_btn:
            gui_w = int(round(open_btn["x"] + back_btn["x"] + back_btn["w"]))
        else:
            gui_w = int(round(ui_bounds()["window"][2]))
        cols_w = min(gui_w, 404)
        left = (gui_w - cols_w) // 2
        list_top = 32

        opened = False
        rows = (3, 2, 0, 1, 4, 5)
        for row_idx in rows:
            ry = list_top + 2 + row_idx * 28 + 14
            h.raw_send(f"click-at {left + 40} {ry}")
            time.sleep(0.06)
            btns_after = h.screen().get("buttons", [])
            cand = next((b for b in btns_after if b.get("label") in ("Config", "Настройки")), None)
            if cand is None and len(btns_after) >= 3:
                cand = btns_after[-3]
            if cand is not None and cand.get("enabled") is True:
                cx = int(round(cand["x"] + cand["w"] / 2.0))
                cy = int(round(cand["y"] + cand["h"] / 2.0))
                h.raw_send(f"click-at {cx} {cy}")
                time.sleep(0.08)
                if on_title:
                    opened = True
                    break
                if ui_bounds().get("global_open") is True:
                    opened = True
                    break
                h.raw_send("key esc tap")
                time.sleep(0.08)
        assert opened, f"Could not open RReturn Global Config from Mods page: {h.screen().get('buttons', [])}"

    try:
        h.raw_send("key m tap")
        time.sleep(0.08)
        assert h.screen().get("screen") == "mod", f"Expected mod screen after M, got: {h.screen()}"
        b_world = ui_bounds()
        assert b_world.get("mode") == "world", b_world
        assert "tab.slots" in b_world["controls"], f"Expected Slots tab in World menu: {b_world['controls'].keys()}"
        assert "tab.players" in b_world["controls"], f"Expected Players tab in World menu: {b_world['controls'].keys()}"
        if b_world.get("active_tab") != "rollback":
            rx, ry = ui_pt("tab.rollback")
            h.raw_send(f"click-at {rx} {ry}")
            time.sleep(0.06)
        ax, ay = ui_pt("opt.auto_save")
        h.raw_send(f"click-at {ax} {ay}")
        time.sleep(0.10)
        h.raw_send(f"screenshot {scratch_dir / 'world_k_menu.png'}")
        time.sleep(0.06)
        h.raw_send("key esc tap")
        time.sleep(0.08)
        assert h.screen().get("screen") == "playing", f"Expected playing after closing K menu, got: {h.screen()}"
        assert world_a_cfg_path.is_file(), f"Missing per-world settings at {world_a_cfg_path}"
        world_a_before = json.loads(world_a_cfg_path.read_text(encoding="utf-8"))
        assert world_a_before["autosave"]["auto_save"] is True, world_a_before

        h.raw_send("options mods")
        time.sleep(0.08)
        assert h.screen().get("screen") == "options", f"Expected options screen, got: {h.screen()}"
        open_rreturn_from_mods_page()

        assert h.screen().get("screen") == "options", f"Expected Global modal overlay on options screen, got: {h.screen()}"
        bg = ui_bounds()
        assert bg.get("mode") == "global", f"Expected Global mode via Mods->Config: {bg}"
        assert bg.get("global_open") is True, bg
        assert bg.get("active_tab") == "rollback", bg
        for forbidden in ("tab.players", "tab.slots", "jump.open_players"):
            assert forbidden not in bg["controls"], f"World-only control '{forbidden}' must be hidden in Global mode"
        assert not any(k.startswith("jump.per_player.") for k in bg["controls"]), bg["controls"].keys()

        sx, sy = ui_pt("tab.scrub")
        h.raw_send(f"click-at {sx} {sy}")
        time.sleep(0.06)
        bg_scrub = ui_bounds()
        assert bg_scrub.get("active_tab") == "scrub", bg_scrub
        assert "jump.open_players" not in bg_scrub["controls"], bg_scrub["controls"].keys()
        assert "tab.players" not in bg_scrub["controls"], bg_scrub["controls"].keys()
        assert "tab.slots" not in bg_scrub["controls"], bg_scrub["controls"].keys()
        sc_x, sc_y = ui_pt("opt.scrub_enabled")
        h.raw_send(f"click-at {sc_x} {sc_y}")
        time.sleep(0.06)

        rb_x, rb_y = ui_pt("tab.rollback")
        h.raw_send(f"click-at {rb_x} {rb_y}")
        time.sleep(0.06)
        g_ax, g_ay = ui_pt("opt.auto_save")
        h.raw_send(f"click-at {g_ax} {g_ay}")
        time.sleep(0.06)
        dx, dy = ui_pt("opt.death_rollback")
        h.raw_send(f"click-at {dx} {dy}")
        time.sleep(0.06)
        bx, by = ui_pt("opt.blocks")
        h.raw_send(f"click-at {bx} {by}")
        time.sleep(0.10)
        rb_pts = dict(ui_bounds()["controls"])
        h.raw_send(f"screenshot {scratch_dir / 'global_mods_menu.png'}")
        time.sleep(0.06)

        assert global_cfg_path.is_file(), f"Expected global settings at {global_cfg_path}"
        g_cfg = json.loads(global_cfg_path.read_text(encoding="utf-8"))
        assert g_cfg["death_rollback"] is False, g_cfg
        assert g_cfg["checkpointPolicy"]["rollback"]["blocks"] is False, g_cfg
        assert g_cfg["scrub"]["enabled"] is True, g_cfg
        assert g_cfg["autosave"]["auto_save"] is False, g_cfg

        live_a = h.rreturn("json")
        assert live_a.get("death_rollback") is True, f"Global edit leaked into live world: {live_a}"
        assert live_a.get("scrub_enabled") is False, f"Global edit leaked into live world: {live_a}"
        assert live_a.get("auto_save") is True, f"Global edit leaked into live world: {live_a}"
        assert h.rreturn("policy get").get("blocks") is True, "Global edit leaked blocks policy into live world"
        assert json.loads(world_a_cfg_path.read_text(encoding="utf-8")) == world_a_before

        h.raw_send("key esc tap")
        time.sleep(0.08)
        bg_closed = ui_bounds()
        assert bg_closed.get("global_open") is False, bg_closed
        assert h.screen().get("screen") == "options", f"Expected options after closing modal, got: {h.screen()}"
        for _ in range(3):
            scr = h.screen().get("screen")
            if scr == "options":
                h.raw_send("key esc tap")
                time.sleep(0.08)
            elif scr == "paused":
                h.raw_send("resume")
                time.sleep(0.08)
            else:
                break
        assert h.screen().get("screen") == "playing", f"Expected playing after exiting Mods, got: {h.screen()}"

        world_b = f"rreturn_e2e_cfg_b_{int(time.time())}"
        h.open_world(world_b, seed=54321)
        live_b = h.rreturn("json")
        assert live_b.get("death_rollback") is False, f"New world did not inherit death_rollback=false: {live_b}"
        assert live_b.get("scrub_enabled") is True, f"New world did not inherit scrub_enabled=true: {live_b}"
        assert live_b.get("auto_save") is False, f"New world inherited World A's auto_save=true: {live_b}"
        assert h.rreturn("policy get").get("blocks") is False, "New world did not inherit blocks=false"
        world_b_cfg_path = _world_settings_path(h)
        assert world_b_cfg_path.is_file(), f"Expected frozen world settings at {world_b_cfg_path}"

        h.open_world(orig_world, seed=12345)
        live_a2 = h.rreturn("json")
        assert live_a2.get("death_rollback") is True, f"Existing World A mutated by Global/World B: {live_a2}"
        assert live_a2.get("scrub_enabled") is False, f"Existing World A mutated by Global/World B: {live_a2}"
        assert live_a2.get("auto_save") is True, f"Existing World A lost its auto_save=true: {live_a2}"
        assert h.rreturn("policy get").get("blocks") is True, "Existing World A lost blocks=true"

        assert h.exit_to_title(), "Failed to exit to title screen"
        title_btns = h.screen().get("buttons", [])
        mods_btn = next((b for b in title_btns if b.get("label") in ("Mods", "Mods...", "Моды")), None)
        assert mods_btn is not None, f"Missing Mods button on title screen: {title_btns}"
        h.raw_send(f"click-button {mods_btn['label']}")
        time.sleep(0.08)
        mods_btns = h.screen().get("buttons", [])
        assert any(b.get("label") in ("Config", "Настройки") for b in mods_btns), (
            f"Expected Mods screen after clicking Mods on title, got: {mods_btns}"
        )
        open_rreturn_from_mods_page(on_title=True)
        time.sleep(0.08)
        h.raw_send(f"screenshot {scratch_dir / 'global_title_mods_menu.png'}")
        time.sleep(0.06)

        dx, dy = rb_pts["opt.death_rollback"]
        h.raw_send(f"click-at {dx} {dy}")
        time.sleep(0.06)
        bx, by = rb_pts["opt.blocks"]
        h.raw_send(f"click-at {bx} {by}")
        time.sleep(0.06)
        g_ax, g_ay = rb_pts["opt.auto_save"]
        h.raw_send(f"click-at {g_ax} {g_ay}")
        time.sleep(0.06)
        sx, sy = rb_pts["tab.scrub"]
        h.raw_send(f"click-at {sx} {sy}")
        time.sleep(0.06)
        sc_x, sc_y = bg_scrub["controls"]["opt.scrub_enabled"]
        h.raw_send(f"click-at {sc_x} {sc_y}")
        time.sleep(0.08)
        g_reset = json.loads(global_cfg_path.read_text(encoding="utf-8"))
        assert g_reset["death_rollback"] is True and g_reset["scrub"]["enabled"] is False, g_reset
        assert g_reset["autosave"]["auto_save"] is True, g_reset
        assert g_reset["checkpointPolicy"]["rollback"]["blocks"] is True, g_reset

        cx, cy = rb_pts["close"]
        h.raw_send(f"click-at {cx} {cy}")
        time.sleep(0.08)
        after_close_btns = h.screen().get("buttons", [])
        assert any(b.get("label") in ("Config", "Настройки") for b in after_close_btns), (
            f"Expected return to Mods screen after X close, got: {after_close_btns}"
        )
        for _ in range(3):
            btns_now = h.screen().get("buttons", [])
            back_btn = next((b for b in btns_now if b.get("label") in ("Back", "Назад", "Done", "Готово")), None)
            if back_btn is not None:
                h.raw_send(f"click-button {back_btn['label']}")
                time.sleep(0.08)
            else:
                break
        final_title_btns = h.screen().get("buttons", [])
        assert any(b.get("label") in ("Mods", "Mods...", "Моды", "Singleplayer", "Одиночная игра") for b in final_title_btns), (
            f"Expected return to main title menu after Esc from Mods, got: {final_title_btns}"
        )
    finally:
        for _ in range(3):
            try:
                scr = h.screen().get("screen")
                if scr in ("mod", "options"):
                    h.raw_send("key esc tap")
                    time.sleep(0.08)
                elif scr == "paused":
                    h.raw_send("resume")
                    time.sleep(0.08)
                else:
                    break
            except Exception:
                break
        if backup_global is not None:
            global_cfg_path.parent.mkdir(parents=True, exist_ok=True)
            global_cfg_path.write_text(backup_global, encoding="utf-8")
        else:
            global_cfg_path.unlink(missing_ok=True)
        if h.world != orig_world or h.screen().get("screen") != "playing":
            h.open_world(orig_world, seed=12345)
        h.rreturn("death on")
        h.rreturn("scrub off")
        h.rreturn("autosave adaptive")
        h.rreturn("autosave off")
        h.rreturn("policy reset")
        h.rreturn("scrub policy reset")
        h.wait(2)


def test_127_ui_polish_boss_default_players_heads_and_modes(h):
    """Fresh defaults turn boss autosave off; Global omits badge; Scrub omits prefix; Players shows 3 modes + head icons."""
    orig_world = h.world
    global_cfg_path = _global_settings_path(h)
    backup_global = global_cfg_path.read_text(encoding="utf-8") if global_cfg_path.is_file() else None
    global_cfg_path.unlink(missing_ok=True)
    fresh_world = f"{orig_world}_polish_{h.current_test_id}"
    h.open_world(fresh_world, seed=12345)

    def ui_bounds():
        res = h.rreturn("ui bounds")
        assert isinstance(res, dict) and "controls" in res, f"Expected ui bounds dict: {res}"
        return res

    def ui_pt(tag):
        controls = ui_bounds()["controls"]
        assert tag in controls, f"Missing UI hit control '{tag}' in {sorted(controls.keys())}"
        return controls[tag]

    try:
        st_json = h.rreturn("json")
        assert st_json.get("save_on_boss_defeat") is False, (
            f"Expected save_on_boss_defeat to default to False: {st_json}"
        )

        root = Path(__file__).resolve().parents[4]
        for lang_name in ("ru_ru.json", "en_us.json"):
            lang_data = json.loads((root / "assets/rreturn/lang" / lang_name).read_text(encoding="utf-8"))
            assert "rreturn.ui.global.badge" not in lang_data, f"Stale global.badge key in {lang_name}"
            for k in (
                "rreturn.ui.group.scrub_world",
                "rreturn.ui.group.scrub_entities",
                "rreturn.ui.group.scrub_player",
                "rreturn.ui.group.scrub_rules",
            ):
                val = lang_data[k]
                assert not val.upper().startswith(("СКРАБ:", "SCRUB:")), f"Prefix left in {lang_name} {k}={val}"
            ec_desc = lang_data["rreturn.ui.opt.player_ender_chest.desc"]
            assert "27" not in ec_desc and len(ec_desc) <= 32, (
                f"Expected concise ender chest desc without '27' in {lang_name}: {ec_desc}"
            )

        h.raw_send("key m tap")
        h.wait(1)
        px, py = ui_pt("tab.players")
        h.raw_send(f"click-at {px} {py}")
        h.wait(2)
        b_pl = ui_bounds()
        ctrls = b_pl["controls"]
        for expected in ("anchor.mode.manual", "anchor.mode.everyone", "anchor.mode.rotating"):
            assert expected in ctrls, f"Missing 3-mode anchor button {expected}: {sorted(ctrls.keys())}"
        for removed in ("anchor.mode.fixed", "anchor.mode.multi"):
            assert removed not in ctrls, f"Removed anchor button {removed} still present: {sorted(ctrls.keys())}"

        heads = b_pl.get("player_heads", {})
        sel_uuid = b_pl.get("selected_player")
        assert sel_uuid and sel_uuid in heads and heads[sel_uuid], (
            f"Missing resolved head sprite for selected player {sel_uuid}: {heads}"
        )

        for seg, expected_mode in (
            ("anchor.mode.everyone", "everyone"),
            ("anchor.mode.rotating", "rotating"),
            ("anchor.mode.manual", "manual"),
        ):
            sx, sy = ui_pt(seg)
            h.raw_send(f"click-at {sx} {sy}")
            h.wait(1)
            assert h.rreturn("json").get("anchor_mode") == expected_mode, (
                f"Clicking {seg} did not set {expected_mode}: {h.rreturn('json')}"
            )

        h.rreturn("anchor mode fixed")
        assert h.rreturn("json").get("anchor_mode") == "manual"
        h.rreturn("anchor mode multi")
        assert h.rreturn("json").get("anchor_mode") == "manual"
        h.raw_send("key esc tap")
        h.wait(1)

        h.raw_send("options mods")
        h.wait(1)
        btns = h.screen().get("buttons", [])
        open_btn = next((b for b in btns if b.get("label") in ("Open Mods Folder", "Открыть папку модов")), None)
        back_btn = next((b for b in btns if b.get("label") in ("Back", "Назад")), None)
        gui_w = int(round(open_btn["x"] + back_btn["x"] + back_btn["w"])) if open_btn and back_btn else 427
        left = (gui_w - min(gui_w, 404)) // 2
        for row_idx in (3, 2, 0, 1, 4, 5):
            h.raw_send(f"click-at {left + 40} {34 + row_idx * 28 + 14}")
            time.sleep(0.06)
            cand = next((b for b in h.screen().get("buttons", []) if b.get("label") in ("Config", "Настройки")), None)
            if cand and cand.get("enabled"):
                h.raw_send(f"click-at {int(round(cand['x'] + cand['w'] * 0.5))} {int(round(cand['y'] + cand['h'] * 0.5))}")
                time.sleep(0.08)
                if ui_bounds().get("global_open") is True:
                    break
                h.raw_send("key esc tap")
                time.sleep(0.08)
        bg = ui_bounds()
        assert bg.get("mode") == "global" and bg.get("global_open") is True, bg
        assert bg.get("global_badge") is None, f"Global badge must be removed: {bg}"
        sub = bg.get("header_sub", "").lower()
        assert "нов" in sub or "new" in sub, f"Expected new-worlds subtitle in Global header: {bg}"
        h.raw_send("key esc tap")
        time.sleep(0.08)
    finally:
        for _ in range(3):
            try:
                scr = h.screen().get("screen")
                if scr in ("mod", "options"):
                    h.raw_send("key esc tap")
                    time.sleep(0.08)
                elif scr == "paused":
                    h.raw_send("resume")
                    time.sleep(0.08)
                else:
                    break
            except Exception:
                break
        if backup_global is not None:
            global_cfg_path.parent.mkdir(parents=True, exist_ok=True)
            global_cfg_path.write_text(backup_global, encoding="utf-8")
        else:
            global_cfg_path.unlink(missing_ok=True)
        h.open_world(orig_world, seed=12345)


def test_164_operation_status_hud_badge_and_toggle(h):
    """Test 164: Dedicated System->Interface toggle for in-game save/rollback status badge + real timing."""
    setup_clean_env(h)
    world_cfg_path = default_saves_dir(h.instance) / h.world / "rreturn" / "settings.json"

    def _ui():
        raw = h.rreturn("ui state")
        return json.loads(raw) if isinstance(raw, str) else raw

    try:
        # 1) Off by default: F7/F8 must NOT display status badge
        h.rreturn("status_hud off")
        h.wait(2)
        h.raw_send("key key.keyboard.f7 tap")
        h.wait(4)
        sh_off = _ui().get("status_hud") or {}
        assert sh_off.get("enabled") is False and sh_off.get("visible") is False, sh_off

        # 2) Toggle ON via Settings UI -> System -> Interface -> opt.status_hud
        h.rreturn("ui system")
        h.wait(3)
        b = h.rreturn("ui bounds")
        assert isinstance(b, dict) and "opt.status_hud" in b.get("controls", {}), b
        pt = b["controls"]["opt.status_hud"]
        cx = (pt[0] + pt[2] * 0.5) if len(pt) == 4 else pt[0]
        cy = (pt[1] + pt[3] * 0.5) if len(pt) == 4 else pt[1]
        h.raw_send(f"click-at {cx:.1f} {cy:.1f}")
        h.wait(3)
        h.raw_send("key esc tap")
        h.wait(3)

        assert world_cfg_path.is_file(), f"Missing world settings file: {world_cfg_path}"
        cfg = json.loads(world_cfg_path.read_text(encoding="utf-8"))
        assert cfg.get("ui", {}).get("status_hud") is True, cfg
        assert (_ui().get("status_hud") or {}).get("enabled") is True, _ui().get("status_hud")

        # 3) F7 save -> done with real positive elapsed_ms and valid top-right rect
        h.raw_send("key key.keyboard.f7 tap")
        sh_save = None
        for _ in range(15):
            h.wait(1)
            cand = _ui().get("status_hud") or {}
            if cand.get("kind") == "save" and cand.get("phase") == "done":
                sh_save = cand
                break
        assert sh_save and sh_save.get("visible") is True, f"Save status badge did not complete: {_ui().get('status_hud')}"
        assert sh_save.get("elapsed_ms", 0.0) > 0.0, sh_save
        rect = sh_save.get("rect") or [0, 0, 0, 0]
        assert rect[2] >= 80.0 and rect[3] >= 18.0, f"Invalid status badge rect: {sh_save}"

        # 4) Cold F8 rollback -> completes cleanly to done with positive elapsed_ms
        h.command("setblock 1 65 1 minecraft:gold_block")
        h.wait(2)
        h.rreturn("purge_memory")
        h.wait(2)
        h.raw_send("key key.keyboard.f8 tap")
        sh_load = None
        for _ in range(25):
            h.wait(1)
            cand = _ui().get("status_hud") or {}
            if cand.get("kind") == "rollback" and cand.get("phase") == "done":
                sh_load = cand
                break
        assert sh_load and sh_load.get("visible") is True, f"Rollback status badge did not complete: {_ui().get('status_hud')}"
        assert sh_load.get("elapsed_ms", 0.0) > 0.0, sh_load
        assert "gold_block" not in h.block(1, 65, 1).get("block", ""), "Cold F8 rollback did not revert gold_block"

        # 5) Death rollback -> shows death_rollback -> done strictly after client sync
        h.command("damage @s 30 minecraft:generic")
        sh_death = None
        for _ in range(25):
            h.wait(1)
            cand = _ui().get("status_hud") or {}
            if cand.get("kind") == "death_rollback" and cand.get("phase") == "done":
                sh_death = cand
                break
        assert sh_death and sh_death.get("visible") is True, f"Death rollback badge did not complete: {_ui().get('status_hud')}"
        assert sh_death.get("elapsed_ms", 0.0) > 0.0, sh_death

        # 6) Toggle OFF via Settings UI clears badge immediately and persists false
        h.rreturn("ui system")
        h.wait(3)
        b2 = h.rreturn("ui bounds")
        pt2 = b2["controls"]["opt.status_hud"]
        cx2 = (pt2[0] + pt2[2] * 0.5) if len(pt2) == 4 else pt2[0]
        cy2 = (pt2[1] + pt2[3] * 0.5) if len(pt2) == 4 else pt2[1]
        h.raw_send(f"click-at {cx2:.1f} {cy2:.1f}")
        h.wait(3)
        h.raw_send("key esc tap")
        h.wait(3)
        sh_final = _ui().get("status_hud") or {}
        assert sh_final.get("enabled") is False and sh_final.get("visible") is False, sh_final
        cfg2 = json.loads(world_cfg_path.read_text(encoding="utf-8"))
        assert cfg2.get("ui", {}).get("status_hud") is False, cfg2
    finally:
        try:
            h.rreturn("status_hud off")
        except Exception:
            pass
        h.close_screen()
        h.command("setblock 1 65 1 minecraft:air")





