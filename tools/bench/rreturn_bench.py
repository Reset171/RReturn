import argparse
import os
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.e2e.rreturn_harness import (
    RReturnHarness,
    cleanup_stale_sockets,
    default_saves_dir,
    purge_test_worlds_on_disk,
)


def fmt_ns(ns):
    if ns is None:
        return "0 ns"
    ns = float(ns)
    if ns < 1_000.0:
        return f"{ns:.0f} ns"
    if ns < 1_000_000.0:
        return f"{ns / 1_000.0:.2f} µs"
    return f"{ns / 1_000_000.0:.3f} ms"


def calc_stats_ns(samples):
    if not samples:
        return {"min_ns": 0, "p50_ns": 0, "p95_ns": 0, "p99_ns": 0, "max_ns": 0, "mean_ns": 0}
    s = sorted(samples)
    n = len(s)
    pct = lambda num: s[((n - 1) * num) // 100]
    return {
        "min_ns": s[0],
        "p50_ns": pct(50),
        "p95_ns": pct(95),
        "p99_ns": pct(99),
        "max_ns": s[-1],
        "mean_ns": sum(s) // n,
    }


def wait_streaming_idle(h, max_ticks=60):
    for _ in range(max_ticks // 2):
        st = h.rreturn("status --json")
        if isinstance(st, dict) and not st.get("streaming_busy", False):
            return
        h.wait(2)


def print_banner(title):
    print(f"\n=== {title} ===")


def print_save_breakdown(sb, se2e, bg_ns, wall_ns, label):
    total = sb.get("total_ns", 0)
    print(f"\n[{label}] F6 Save (Server: {fmt_ns(total)} | E2E IPC: {fmt_ns(se2e.get('total_ns', 0))} | Harness Wall: {fmt_ns(wall_ns)})")
    print(f"  |-- cart_flush:      {fmt_ns(sb.get('cart_flush_ns', 0))} | players: {fmt_ns(sb.get('players_ns', 0))}")
    print(f"  |-- chunks (CoW):    {fmt_ns(sb.get('chunks_ns', 0))} (reused={sb.get('cow_chunks_reused', False)}) | be: {fmt_ns(sb.get('be_ns', 0))}")
    print(f"  |-- entities (CoW):  {fmt_ns(sb.get('entities_ns', 0))} (lists_reused={sb.get('cow_entity_lists_reused', 0)}/13)")
    print(f"  |-- globals:         {fmt_ns(sb.get('globals_ns', 0))} | client_snap: {fmt_ns(sb.get('client_snap_ns', 0))}")
    print(f"  |-- queue_persist:   {fmt_ns(sb.get('queue_persist_ns', 0))} | client_ui: {fmt_ns(sb.get('client_ui_ns', 0))}")
    print(f"  +-- bg_disk_worker:  {fmt_ns(bg_ns)} (chunks={sb.get('chunks', 0)}, mobs={sb.get('mobs', 0)})")


def print_rollback_breakdown(rb, cli, le2e, wall_ns, label):
    total = rb.get("total_ns", 0)
    mode = "HOT-RAM" if rb.get("is_hot_ram") else ("DISK-COLD" if rb.get("disk_restored") else "STREAM-REBUILD")
    print(
        f"\n[{label}] F7 Server: {fmt_ns(total)} [{mode}] | Client: {fmt_ns(cli.get('total_ns', 0))} "
        f"| E2E IPC: {fmt_ns(le2e.get('total_ns', 0))} | Harness Wall: {fmt_ns(wall_ns)}"
    )
    rows = [
        ("hydrate", rb.get("hydrate_ns", 0)),
        ("flush_save", rb.get("flush_save_ns", 0)),
        ("disk_files", rb.get("disk_files_ns", 0)),
        ("streaming", rb.get("streaming_ns", 0)),
        ("globals", rb.get("globals_ns", 0)),
        ("bosses", rb.get("bosses_ns", 0)),
        ("future_mca", rb.get("future_mca_ns", 0)),
        ("blocks", rb.get("blocks_ns", 0)),
        ("containers", rb.get("containers_ns", 0)),
        ("ticks", rb.get("ticks_ns", 0)),
        ("entities", rb.get("entities_ns", 0)),
        ("sculk", rb.get("sculk_ns", 0)),
        ("player", rb.get("player_ns", 0)),
        ("client_snap", rb.get("client_snap_ns", 0)),
        ("other", rb.get("other_ns", 0)),
    ]
    for name, ns in rows:
        pct = (ns / total * 100.0) if total > 0 else 0.0
        print(f"  |-- {name:<12}: {fmt_ns(ns):>11} ({pct:5.1f}%)")
    print(
        f"  +-- Client [swapped={cli.get('chunks_swapped', 0)}/{cli.get('chunks_total', 0)}, "
        f"dirty_sec={cli.get('sections_dirtied', 0)}, delta_cursor={cli.get('used_delta_cursor', False)}]: "
        f"reset={fmt_ns(cli.get('reset_ns', 0))}, lookup={fmt_ns(cli.get('lookup_ns', 0))}, "
        f"scan_swap={fmt_ns(cli.get('scan_swap_ns', 0))}, poll_remote={fmt_ns(cli.get('poll_remote_ns', 0))}, "
        f"ui={fmt_ns(cli.get('ui_ns', 0))}"
    )


def bench_in_engine_micro(h, iters):
    print_banner(f"БЕНЧМАРК 1: Внутриигровой наносекундный микробенчмарк ({iters} итераций)")
    wait_streaming_idle(h)
    res = h.rreturn(f"bench run {iters}")
    assert isinstance(res, dict) and "idle_f6_ns" in res, f"Unexpected bench run response: {res}"
    print(f"  Чанки: {res.get('chunks')} | Мобы: {res.get('mobs')} | Итерации: {res.get('iters')}")
    for key, title in (
        ("idle_f6_ns", "Idle Hot F6 (Server CoW)"),
        ("idle_f7_ns", "Idle Hot F7 (Server CoW)"),
        ("dirty1_f6_ns", "1-Block Dirty Hot F6"),
        ("dirty1_f7_ns", "1-Block Dirty Hot F7"),
    ):
        s = res[key]
        print(
            f"  |-- {title:<26}: min={fmt_ns(s['min_ns'])} | p50={fmt_ns(s['p50_ns'])} | "
            f"p95={fmt_ns(s['p95_ns'])} | p99={fmt_ns(s['p99_ns'])} | max={fmt_ns(s['max_ns'])}"
        )
    return res


def bench_hot_f6_save(h):
    print_banner("БЕНЧМАРК 2: Горячее сохранение F6 + фоновая запись на диск")
    h.tp(2000.5, 65, 2000.5)
    h.wait(8)
    wait_streaming_idle(h)

    t0 = time.perf_counter_ns()
    h.rreturn("set")
    wall_ns = time.perf_counter_ns() - t0
    h.wait(2)
    h.rreturn("slot list")
    bj = h.rreturn("bench --json")
    sb = bj.get("last_save_benchmark") or {}
    se2e = bj.get("last_save_e2e_benchmark") or {}
    bg_ns = bj.get("bg_disk_persist_last_ns", 0)
    print_save_breakdown(sb, se2e, bg_ns, wall_ns, "Hot F6 Save")
    return {"save": sb, "save_e2e": se2e, "bg_ns": bg_ns, "wall_ns": wall_ns}


def bench_100k_blocks(h):
    print_banner("БЕНЧМАРК 3: Горячий F7 откат 100 000+ изменённых блоков")
    h.command("gamerule max_block_modifications 2000000")
    h.tp(3000.5, 65, 3000.5)
    h.wait(8)
    wait_streaming_idle(h)
    h.wait(6)

    h.rreturn("set")
    h.wait(2)
    t0_fill = time.perf_counter_ns()
    h.command("fill 2975 65 2975 3025 105 3025 minecraft:stone")
    fill_ns = time.perf_counter_ns() - t0_fill
    h.wait(4)

    t0_load = time.perf_counter_ns()
    h.rreturn("load")
    wall_ns = time.perf_counter_ns() - t0_load
    h.wait(6)

    b = h.block(3000, 85, 3000)
    assert b.get("block") == "minecraft:air", f"Block rollback failed: {b}"

    bj = h.rreturn("bench --json")
    rb = bj.get("last_benchmark") or {}
    cli = bj.get("last_client_rollback_benchmark") or {}
    le2e = bj.get("last_load_e2e_benchmark") or {}
    print(f"  /fill 100K время: {fmt_ns(fill_ns)}")
    print_rollback_breakdown(rb, cli, le2e, wall_ns, "Hot F7 100K Blocks")

    h.command("fill 2975 65 2975 3025 105 3025 minecraft:air")
    h.wait(4)
    return {"rb": rb, "cli": cli, "e2e": le2e, "wall_ns": wall_ns}


def bench_200_mobs(h):
    print_banner("БЕНЧМАРК 4: Горячий F7 откат 200 мобов с активным ИИ")
    h.tp(4000.5, 65, 4000.5)
    h.command("kill @e[type=!player,distance=..64]")
    h.wait(8)
    wait_streaming_idle(h)
    h.wait(6)

    h.rreturn("set")
    h.wait(2)

    for _ in range(40):
        h.command("summon zombie 4000 65 4000")
        h.command("summon cow 4000 65 4000")
        h.command("summon creeper 4000 65 4000")
        h.command("summon skeleton 4000 65 4000")
        h.command("summon pig 4000 65 4000")
    h.wait(4)
    mobs_before = len(h.entities(radius=32).get("entities", []))

    t0_load = time.perf_counter_ns()
    h.rreturn("load")
    wall_ns = time.perf_counter_ns() - t0_load
    h.wait(4)

    mobs_after = len(h.entities(radius=32).get("entities", []))
    assert mobs_after == 0, f"Future mobs leaked after rollback: {mobs_after}"

    bj = h.rreturn("bench --json")
    rb = bj.get("last_benchmark") or {}
    cli = bj.get("last_client_rollback_benchmark") or {}
    le2e = bj.get("last_load_e2e_benchmark") or {}
    print(f"  Мобы: до отката={mobs_before}, после отката={mobs_after}")
    print_rollback_breakdown(rb, cli, le2e, wall_ns, "Hot F7 200 Mobs")
    h.command("kill @e[type=!player,distance=..64]")
    h.wait(2)
    return {"rb": rb, "cli": cli, "e2e": le2e, "wall_ns": wall_ns}


def bench_tnt_explosion(h):
    print_banner("БЕНЧМАРК 5: Горячий F7 откат после взрыва 100 блоков ТНТ")
    h.tp(5000.5, 65, 5000.5)
    h.wait(8)
    h.command("fill 4995 64 4995 5005 64 5005 minecraft:stone")
    h.wait(4)
    wait_streaming_idle(h)
    h.wait(6)

    h.rreturn("set")
    h.wait(2)

    h.command("fill 4998 65 4998 5002 68 5002 minecraft:tnt")
    h.wait(2)
    h.command("setblock 5000 65 5000 minecraft:fire")
    h.wait(20)

    t0_load = time.perf_counter_ns()
    h.rreturn("load")
    wall_ns = time.perf_counter_ns() - t0_load
    h.wait(4)

    assert "stone" in h.block(5000, 64, 5000).get("block", ""), "TNT floor did not restore"
    assert "air" in h.block(5000, 65, 5000).get("block", ""), "TNT residual block leaked"

    bj = h.rreturn("bench --json")
    rb = bj.get("last_benchmark") or {}
    cli = bj.get("last_client_rollback_benchmark") or {}
    le2e = bj.get("last_load_e2e_benchmark") or {}
    print_rollback_breakdown(rb, cli, le2e, wall_ns, "Hot F7 100 TNT")
    h.command("fill 4995 64 4995 5005 75 5005 minecraft:air")
    h.wait(2)
    return {"rb": rb, "cli": cli, "e2e": le2e, "wall_ns": wall_ns}


def bench_rapid_and_cold(h):
    print_banner("БЕНЧМАРК 6: Rapid-Fire 10x F7 + Холодный Disk Load (chunks_fast.rrch)")
    h.tp(0.5, 65, 0.5)
    h.wait(6)
    wait_streaming_idle(h)
    h.wait(6)
    h.rreturn("set")
    h.wait(2)

    # Warmup 2
    for _ in range(2):
        h.command("setblock 0 66 0 minecraft:gold_block")
        h.rreturn("load")

    rf_server_ns = []
    rf_client_ns = []
    rf_wall_ns = []
    last_rf_cli = {}
    for _ in range(10):
        h.command("setblock 0 66 0 minecraft:gold_block")
        t0 = time.perf_counter_ns()
        h.rreturn("load")
        rf_wall_ns.append(time.perf_counter_ns() - t0)
        bj = h.rreturn("bench --json")
        rf_server_ns.append((bj.get("last_benchmark") or {}).get("total_ns", 0))
        last_rf_cli = bj.get("last_client_rollback_benchmark") or {}
        rf_client_ns.append(last_rf_cli.get("total_ns", 0))
        h.wait(1)

    s_srv = calc_stats_ns(rf_server_ns)
    s_cli = calc_stats_ns(rf_client_ns)
    s_wall = calc_stats_ns(rf_wall_ns)
    print(f"  [Rapid-Fire 10x] Server: min={fmt_ns(s_srv['min_ns'])} | p50={fmt_ns(s_srv['p50_ns'])} | p95={fmt_ns(s_srv['p95_ns'])} | max={fmt_ns(s_srv['max_ns'])}")
    print(f"  [Rapid-Fire 10x] Client: min={fmt_ns(s_cli['min_ns'])} | p50={fmt_ns(s_cli['p50_ns'])} | p95={fmt_ns(s_cli['p95_ns'])} | max={fmt_ns(s_cli['max_ns'])}")
    print(f"  [Rapid-Fire 10x] Wall:   min={fmt_ns(s_wall['min_ns'])} | p50={fmt_ns(s_wall['p50_ns'])} | p95={fmt_ns(s_wall['p95_ns'])} | max={fmt_ns(s_wall['max_ns'])}")
    print(
        f"    -> Client detail: swapped={last_rf_cli.get('chunks_swapped', 0)}, "
        f"dirty_sec={last_rf_cli.get('sections_dirtied', 0)}, "
        f"delta_cursor={last_rf_cli.get('used_delta_cursor', False)}, "
        f"scan_swap={fmt_ns(last_rf_cli.get('scan_swap_ns', 0))}, "
        f"poll_remote={fmt_ns(last_rf_cli.get('poll_remote_ns', 0))}, "
        f"ui={fmt_ns(last_rf_cli.get('ui_ns', 0))}"
    )

    slot = "bench_disk_cold"
    h.tp(6000.5, 65, 6000.5)
    h.command("fill 5990 64 5990 6012 64 6012 minecraft:stone")
    h.command("fill 5990 65 5990 6012 72 6012 minecraft:air")
    h.command("kill @e[type=!player,distance=..64]")
    h.wait(6)
    wait_streaming_idle(h)

    for i in range(10):
        h.command(f"summon villager {5995 + i}.5 65 6003.5 {{Tags:['cold_mob']}}")
        h.command(f"summon zombie {5995 + i}.5 65 5997.5 {{Tags:['cold_mob']}}")
        h.command(f"summon cow {5995 + i}.5 65 6006.5 {{Tags:['cold_mob']}}")
        h.command(f"summon sheep {5995 + i}.5 65 5994.5 {{Tags:['cold_mob']}}")
        h.command(f"summon pig {5995 + i}.5 65 6008.5 {{Tags:['cold_mob']}}")
        h.command(f"summon skeleton {5995 + i}.5 65 5992.5 {{Tags:['cold_mob']}}")
    for i in range(8):
        h.command(
            f"setblock {5996 + i} 65 6000 minecraft:chest"
            "{Items:[{Slot:0b,id:'minecraft:diamond',count:16},{Slot:1b,id:'minecraft:iron_ingot',count:32}]}"
        )
    for i in range(4):
        h.command(
            f"setblock {5996 + i} 65 6001 minecraft:furnace[lit=true]"
            "{Items:[{Slot:0b,id:'minecraft:raw_iron',count:8},{Slot:1b,id:'minecraft:coal',count:4}],lit_time_remaining:120s,cooking_time_spent:50s}"
        )
    h.wait(6)

    t0_save = time.perf_counter_ns()
    h.rreturn(f"save {slot}")
    save_wall_ns = time.perf_counter_ns() - t0_save
    # Flush background worker via slot list
    h.rreturn("slot list")

    bj_s = h.rreturn("bench --json")
    sb_cold = bj_s.get("last_save_benchmark") or {}
    bg_cold_ns = bj_s.get("bg_disk_persist_last_ns", 0)

    slot_path = default_saves_dir(h.instance) / h.world / "rreturn" / "slots" / slot
    rrch_path = slot_path / "chunks_fast.rrch"
    assert rrch_path.is_file(), f"chunks_fast.rrch was not generated at {rrch_path}"
    files = ("checkpoint.rrsn", "ui.rrsn", "rreturn_globals.dat", "chunks_fast.rrch")
    sizes = [f"{fn}={(slot_path / fn).stat().st_size / 1024.0:.1f}KB" for fn in files if (slot_path / fn).is_file()]

    h.command("kill @e[tag=cold_mob]")
    h.command("fill 5996 65 6000 6004 65 6001 minecraft:air")
    h.wait(4)
    h.command("tick freeze")
    h.wait(2)
    h.rreturn("purge_memory")

    t0_load = time.perf_counter_ns()
    h.rreturn(f"load {slot}")
    cold_wall_ns = time.perf_counter_ns() - t0_load
    h.command("tick unfreeze")
    h.wait(6)

    assert h.has_entity("@e[tag=cold_mob]"), "Cold disk load did not restore mobs"
    assert "chest" in h.block(5996, 65, 6000).get("block", ""), "Cold disk load did not restore chest"

    bj_c = h.rreturn("bench --json")
    rb_cold = bj_c.get("last_benchmark") or {}
    cli_cold = bj_c.get("last_client_rollback_benchmark") or {}
    le2e_cold = bj_c.get("last_load_e2e_benchmark") or {}
    print(f"  [Cold Save] F6 wall={fmt_ns(save_wall_ns)}, server={fmt_ns(sb_cold.get('total_ns', 0))}, bg_disk={fmt_ns(bg_cold_ns)}")
    print(f"  [Cold Disk Files] {', '.join(sizes)}")
    print_rollback_breakdown(rb_cold, cli_cold, le2e_cold, cold_wall_ns, "Cold Disk Load (chunks_fast.rrch)")

    h.rreturn("slot select default")
    h.rreturn(f"slot delete {slot}")
    h.command("kill @e[type=!player,distance=..64]")
    h.command("fill 5990 65 5990 6012 72 6012 minecraft:air")
    h.wait(2)
    return {
        "rf_srv": s_srv,
        "rf_cli": s_cli,
        "rf_wall": s_wall,
        "cold_rb": rb_cold,
        "cold_cli": cli_cold,
        "cold_wall_ns": cold_wall_ns,
    }


def main():
    parser = argparse.ArgumentParser(description="RReturn Nanosecond & CoW Stress Benchmark (Isolated)")
    parser.add_argument("--iters", type=int, default=100, help="Iterations for in-engine nanosecond microbench")
    args = parser.parse_args()

    cleanup_stale_sockets()
    world_name = f"rreturn_bench_{int(time.time())}_{os.getpid()}"
    with RReturnHarness(world=world_name) as h:
        print(f"[Bench] Запуск изолированного стенда Horizon (world={world_name})...")
        h.connect(timeout=45)
        h.wait_ready(timeout=60)
        h.rreturn("dev on")
        h.command("gamerule spawn_mobs false")
        h.command("effect give @s minecraft:resistance infinite 4 true")

        try:
            r_micro = bench_in_engine_micro(h, args.iters)
            r_f6 = bench_hot_f6_save(h)
            r_100k = bench_100k_blocks(h)
            r_mobs = bench_200_mobs(h)
            r_tnt = bench_tnt_explosion(h)
            r_rf_cold = bench_rapid_and_cold(h)

            print_banner("СВОДНАЯ ТАБЛИЦА ПРОИЗВОДИТЕЛЬНОСТИ")
            summary = [
                ("In-Engine Idle F6 (p50 / min)", fmt_ns(r_micro["idle_f6_ns"]["p50_ns"]), fmt_ns(r_micro["idle_f6_ns"]["min_ns"]), "-"),
                ("In-Engine Idle F7 (p50 / min)", fmt_ns(r_micro["idle_f7_ns"]["p50_ns"]), fmt_ns(r_micro["idle_f7_ns"]["min_ns"]), "-"),
                ("In-Engine 1-Block F6 (p50 / min)", fmt_ns(r_micro["dirty1_f6_ns"]["p50_ns"]), fmt_ns(r_micro["dirty1_f6_ns"]["min_ns"]), "-"),
                ("In-Engine 1-Block F7 (p50 / min)", fmt_ns(r_micro["dirty1_f7_ns"]["p50_ns"]), fmt_ns(r_micro["dirty1_f7_ns"]["min_ns"]), "-"),
                ("Hot F6 Save (Server / E2E / Bg)", fmt_ns(r_f6["save"].get("total_ns", 0)), fmt_ns(r_f6["save_e2e"].get("total_ns", 0)), fmt_ns(r_f6["bg_ns"])),
                ("Hot F7 100K Blocks (Srv / Cli / Wall)", fmt_ns(r_100k["rb"].get("total_ns", 0)), fmt_ns(r_100k["cli"].get("total_ns", 0)), fmt_ns(r_100k["wall_ns"])),
                ("Hot F7 200 Mobs (Srv / Cli / Wall)", fmt_ns(r_mobs["rb"].get("total_ns", 0)), fmt_ns(r_mobs["cli"].get("total_ns", 0)), fmt_ns(r_mobs["wall_ns"])),
                ("Hot F7 100 TNT (Srv / Cli / Wall)", fmt_ns(r_tnt["rb"].get("total_ns", 0)), fmt_ns(r_tnt["cli"].get("total_ns", 0)), fmt_ns(r_tnt["wall_ns"])),
                ("Rapid-Fire 10x F7 p50 (Srv / Cli / Wall)", fmt_ns(r_rf_cold["rf_srv"]["p50_ns"]), fmt_ns(r_rf_cold["rf_cli"]["p50_ns"]), fmt_ns(r_rf_cold["rf_wall"]["p50_ns"])),
                ("Cold Disk Load (Srv / Cli / Wall)", fmt_ns(r_rf_cold["cold_rb"].get("total_ns", 0)), fmt_ns(r_rf_cold["cold_cli"].get("total_ns", 0)), fmt_ns(r_rf_cold["cold_wall_ns"])),
            ]
            for name, c1, c2, c3 in summary:
                print(f"  {name:<40} | {c1:>11} | {c2:>11} | {c3:>11}")
        finally:
            try:
                h.cleanup_worlds()
            except Exception:
                pass
            if not h.launched_new_process:
                purge_test_worlds_on_disk(h.instance)


if __name__ == "__main__":
    main()
