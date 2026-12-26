"""RReturn test modules package."""


def setup_clean_env(h):
    """Restore server, policy, and player to a clean, loaded survival platform."""
    h.rreturn("dev on")
    rj = h.rreturn("status --json")
    if not isinstance(rj, dict):
        rj = {}

    if rj.get("clock_frozen", True):
        h.command("tick unfreeze")
    h.command("tick rate 20")
    h.command("forceload remove all")
    h.rreturn("policy reset")
    if not (rj.get("head_state") == "branch" and rj.get("current_branch") == "main"):
        h.rreturn("branch switch main")
    if rj.get("death_rollback") is not True:
        h.rreturn("death on")
    if rj.get("auto_save") is not False:
        h.rreturn("autosave off")
    h.rreturn("scrub sensitivity 15")
    if rj.get("scrub_enabled") is not False:
        h.rreturn("scrub off")
    if rj.get("det_tnt_impulse") is not True:
        h.rreturn("tnt_impulse on")

    st = h.state()
    scr = st.get("screen")
    if scr == "dead":
        try:
            h.raw_send("respawn")
            h.wait(4)
        except Exception:
            pass
    elif scr not in ("playing", None):
        try:
            h.close_screen()
        except Exception:
            pass

    p0 = st.get("player", {})
    pos0 = p0.get("position", [999.0, 65.0, 999.0])
    was_far = (
        st.get("dimension") != "minecraft:overworld"
        or abs(pos0[0] - 0.5) > 16.0
        or abs(pos0[2] - 0.5) > 16.0
        or pos0[1] < 60.0
        or pos0[1] > 100.0
    )
    if st.get("dimension") != "minecraft:overworld":
        h.command("execute in minecraft:overworld run tp @s 0.5 65.0 0.5")
    elif was_far:
        h.command("tp @s 0.5 65.0 0.5")

    h.ensure_loaded(0, 64, 0, timeout_ticks=600)
    h.command("fill -3 64 -3 3 64 3 minecraft:stone")
    h.command("fill -3 65 -3 3 70 3 minecraft:air")
    h.command("kill @e[type=!player,distance=..24]")
    h.command("tp @s 0.5 65.0 0.5 0 0")
    rj_p = rj.get("player") if isinstance(rj.get("player"), dict) else {}
    if rj_p.get("game_mode") != "survival":
        h.command("gamemode survival")
    h.command("difficulty normal")
    h.command("time set day")
    h.command("weather clear")
    h.command("effect clear @s")
    h.command("clear @s")

    need_heal = p0.get("health", 0.0) < 19.5
    if need_heal:
        h.command("effect give @s minecraft:instant_health 1 10 true")
    if need_heal or was_far or not p0.get("on_ground", False):
        for _ in range(20):
            p = h.state().get("player", {})
            pos = p.get("position", [999.0, 999.0, 999.0])
            at_platform = (
                abs(pos[0] - 0.5) < 2.0
                and abs(pos[1] - 65.0) < 2.0
                and abs(pos[2] - 0.5) < 2.0
            )
            if p.get("health", 0) >= 19.5 and p.get("on_ground", False) and at_platform:
                break
            if p.get("health", 0) < 19.5:
                h.command("effect give @s minecraft:instant_health 1 10 true")
            h.wait(2)
        if need_heal:
            h.command("effect clear @s")
        h.wait(1)