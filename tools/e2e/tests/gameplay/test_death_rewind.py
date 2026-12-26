"""Tests 9, 10, 18: Fatal fall Return by Death, multiple fall cycles, and post-rewind damage."""

from .. import setup_clean_env


def test_9_return_by_death_fatal_fall(h):
    setup_clean_env(h)
    base_pos = h.state()["player"]["position"]

    h.rreturn("set")
    h.wait(2)

    h.command(f"tp @s {base_pos[0]} 125.0 {base_pos[2]}")

    rewound = False
    for _ in range(35):
        h.wait(3)
        st = h.state()
        p = st.get("player", {})
        if p.get("on_ground") and abs(p.get("position", [0, 0, 0])[1] - base_pos[1]) < 2.0:
            rewound = True
            break
    h.wait(4)

    st_final = h.state()
    assert rewound, "Player did not rewind on fatal fall death"
    assert st_final["player"]["health"] >= 19.0, f"Health not restored to 20: {st_final['player']['health']}"
    assert st_final.get("screen") == "playing", f"Death screen was not suppressed: {st_final.get('screen')}"

    # Death rollback must be as snappy as F7 (no 250ms missed-fence stall, no disk-worker block right after F8).
    st_bench = h.rreturn("status --json")
    cli_bench = st_bench.get("last_client_rollback_benchmark") or {}
    assert cli_bench.get("poll_remote_ns", 999_999_999) < 50_000_000, (
        f"Death rollback stalled waiting on missed fence: {cli_bench}"
    )

    h.raw_send("key key.keyboard.f8 tap")
    h.wait(2)
    h.command(f"tp @s {base_pos[0] + 10.0} {base_pos[1]} {base_pos[2] + 10.0}")
    h.wait(2)
    h.command("damage @s 30 minecraft:generic")
    rewound_fast = False
    for _ in range(25):
        h.wait(2)
        p = h.state().get("player", {})
        if abs(p.get("position", [0, 0, 0])[0] - base_pos[0]) < 2.0:
            rewound_fast = True
            break
    assert rewound_fast, "Immediate death after F8 save did not rewind"
    st_fast = h.rreturn("status --json")
    cli_fast = st_fast.get("last_client_rollback_benchmark") or {}
    srv_fast = st_fast.get("last_benchmark") or {}
    assert cli_fast.get("poll_remote_ns", 999_999_999) < 50_000_000, (
        f"Death rollback after F8 stalled on fence: {cli_fast}"
    )
    assert cli_fast.get("total_ms", 9999.0) < 120.0, (
        f"Death rollback client sync stalled right after F8 save: {cli_fast}"
    )
    assert srv_fast.get("flush_save_ns", 999_999_999) < 50_000_000, (
        f"Death rollback server waited for unrelated disk flush: {srv_fast}"
    )


def test_10_multiple_fall_cycles(h):
    setup_clean_env(h)
    base_pos = h.state()["player"]["position"]

    h.rreturn("set")
    h.wait(2)

    for cycle in (1, 2):
        h.command(f"tp @s {base_pos[0]} 125.0 {base_pos[2]}")
        rewound = False
        for _ in range(35):
            h.wait(3)
            p = h.state().get("player", {})
            if p.get("on_ground") and abs(p.get("position", [0, 0, 0])[1] - base_pos[1]) < 2.0:
                rewound = True
                break
        h.wait(4)
        assert rewound, f"Fall cycle {cycle} did not trigger Return by Death"
        assert h.state()["player"]["health"] >= 19.0, f"Fall cycle {cycle} health not recovered"


def test_18_drowning_and_damage_after_rewind(h):
    setup_clean_env(h)
    base_pos = h.state()["player"]["position"]

    h.rreturn("set")
    h.wait(2)

    h.command(f"tp @s {base_pos[0]} 125.0 {base_pos[2]}")
    for _ in range(35):
        h.wait(3)
        p = h.state().get("player", {})
        if p.get("on_ground") and abs(p.get("position", [0, 0, 0])[1] - base_pos[1]) < 2.0:
            break
    h.wait(4)

    dmg = h.command("damage @s 6 minecraft:generic")
    h.wait(4)
    chat = dmg.get("chat", [])
    assert not any("невосприимчива" in line.lower() or "invulnerable" in line.lower() for line in chat), (
        f"Player remained invulnerable after rewind: {chat}"
    )
    assert h.state()["player"]["health"] <= 18.0, f"Player health did not decrease after generic damage: {h.state()['player']}"

    h.tp(992.5, 61.0, 992.5)
    h.command("fill 990 59 990 994 59 994 minecraft:stone")
    h.command("fill 990 60 990 994 64 994 minecraft:water")
    h.wait(18)
    air = h.state()["player"].get("air", 300)
    assert air < 300, f"Player does not lose air under water after rewind: air={air}"
    h.command("fill 990 60 990 994 64 994 minecraft:air")
    h.tp(0.5, 65, 0.5)


def test_43_potion_effects_cleared_on_rollback(h):
    setup_clean_env(h)
    h.command("effect clear @s")
    h.wait(2)
    h.rreturn("set")
    h.wait(4)

    h.command("effect give @s minecraft:poison 30 1")
    h.wait(4)
    eff_client = h.raw_send("effects")
    active_ids = [e.get("id") for e in eff_client.get("effects", {}).get("active", [])]
    assert any("poison" in str(i) for i in active_ids), f"Poison effect not active on client: {eff_client}"

    h.rreturn("load")
    h.wait(6)

    eff_after = h.raw_send("effects")
    active_after = [e.get("id") for e in eff_after.get("effects", {}).get("active", [])]
    assert not any("poison" in str(i) for i in active_after), (
        f"Poison effect still active on client after rollback: {active_after}"
    )


def test_116_death_rollback_toggle(h):
    """When death_rollback is disabled, dying shows Death screen normally without rewinding; re-enabling restores Return by Death."""
    setup_clean_env(h)
    base_pos = h.state()["player"]["position"]

    try:
        h.rreturn("set")
        h.wait(2)

        h.rreturn("death off")
        h.wait(2)
        assert h.rreturn("json").get("death_rollback") is False

        h.command(f"tp @s {base_pos[0]} 125.0 {base_pos[2]}")
        saw_dead = False
        for _ in range(35):
            h.wait(3)
            st = h.state()
            scr = st.get("screen") or h.screen().get("screen")
            if scr == "dead":
                saw_dead = True
                break
        assert saw_dead, (
            f"Expected normal death screen when death_rollback is OFF, "
            f"got screen={h.screen()} player={h.state().get('player')}"
        )

        h.raw_send("respawn")
        h.wait(6)
        assert h.screen().get("screen") == "playing", f"Expected respawn into playing screen: {h.screen()}"

        h.rreturn("death on")
        h.wait(2)
        assert h.rreturn("json").get("death_rollback") is True
        h.tp(base_pos[0], base_pos[1], base_pos[2])
        h.rreturn("set")
        h.wait(2)

        h.command(f"tp @s {base_pos[0]} 125.0 {base_pos[2]}")
        rewound = False
        for _ in range(35):
            h.wait(3)
            p = h.state().get("player", {})
            if p.get("on_ground") and abs(p.get("position", [0, 0, 0])[1] - base_pos[1]) < 2.0:
                rewound = True
                break
        h.wait(4)
        assert rewound, "Re-enabling death_rollback did not trigger Return by Death"
        assert h.state()["player"]["health"] >= 19.0
        assert h.screen().get("screen") == "playing"
    finally:
        if h.screen().get("screen") == "dead":
            h.raw_send("respawn")
            h.wait(4)
        h.rreturn("death on")
        h.wait(2)
