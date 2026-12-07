use super::super::Game;
use super::benchmark::*;
use super::capture::*;
use super::disk_persist::*;
use super::restore::*;
use super::snapshots::*;
use super::types::*;
use horizon_world::registry::BlockStateId;

fn fnv_mix_u64(h: &mut u64, v: u64) {
    *h ^= v;
    *h = h.wrapping_mul(0x1000_0000_01b3);
}

fn fnv_mix_bytes(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x1000_0000_01b3);
    }
}

fn server_entities_digest(game: &Game<'_>) -> String {
    let mut item_hashes: Vec<u64> = Vec::with_capacity(game.mobs.len() + game.dropped.len() + game.tnts.len());
    for m in game.mobs.iter() {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        fnv_mix_u64(&mut h, 1);
        fnv_mix_bytes(&mut h, m.kind.id.as_bytes());
        fnv_mix_u64(&mut h, m.position.x.to_bits());
        fnv_mix_u64(&mut h, m.position.y.to_bits());
        fnv_mix_u64(&mut h, m.position.z.to_bits());
        fnv_mix_u64(&mut h, m.velocity.x.to_bits());
        fnv_mix_u64(&mut h, m.velocity.y.to_bits());
        fnv_mix_u64(&mut h, m.velocity.z.to_bits());
        fnv_mix_u64(&mut h, u64::from(m.health.to_bits()));
        fnv_mix_u64(&mut h, m.age as u64);
        fnv_mix_u64(&mut h, m.random.state());
        fnv_mix_u64(&mut h, u64::from(m.removed));
        item_hashes.push(h);
    }
    for d in game.dropped.iter() {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        fnv_mix_u64(&mut h, 2);
        fnv_mix_bytes(&mut h, d.stack.item.as_bytes());
        fnv_mix_u64(&mut h, u64::from(d.stack.count));
        fnv_mix_u64(&mut h, d.position.x.to_bits());
        fnv_mix_u64(&mut h, d.position.y.to_bits());
        fnv_mix_u64(&mut h, d.position.z.to_bits());
        fnv_mix_u64(&mut h, d.ticks as u64);
        fnv_mix_u64(&mut h, d.age as u64);
        fnv_mix_u64(&mut h, d.random.state());
        item_hashes.push(h);
    }
    for t in game.tnts.iter() {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        fnv_mix_u64(&mut h, 3);
        fnv_mix_u64(&mut h, t.position.x.to_bits());
        fnv_mix_u64(&mut h, t.position.y.to_bits());
        fnv_mix_u64(&mut h, t.position.z.to_bits());
        fnv_mix_u64(&mut h, t.velocity.x.to_bits());
        fnv_mix_u64(&mut h, t.velocity.y.to_bits());
        fnv_mix_u64(&mut h, t.velocity.z.to_bits());
        fnv_mix_u64(&mut h, t.fuse as u64);
        item_hashes.push(h);
    }
    item_hashes.sort_unstable();
    let mut out: u64 = 0xcbf2_9ce4_8422_2325;
    for sig in item_hashes {
        fnv_mix_u64(&mut out, sig);
    }
    format!("{out:016x}")
}

fn bench_stats_json(samples: &mut [u64]) -> serde_json::Value {
    if samples.is_empty() {
        return serde_json::json!({
            "min_ns": 0, "p50_ns": 0, "p95_ns": 0, "p99_ns": 0, "max_ns": 0, "mean_ns": 0
        });
    }
    samples.sort_unstable();
    let n = samples.len();
    let sum: u128 = samples.iter().map(|&v| u128::from(v)).sum();
    let pct = |num: usize, den: usize| -> u64 {
        let idx = (n.saturating_sub(1) * num) / den;
        samples[idx]
    };
    serde_json::json!({
        "min_ns": samples[0],
        "p50_ns": pct(50, 100),
        "p95_ns": pct(95, 100),
        "p99_ns": pct(99, 100),
        "max_ns": samples[n - 1],
        "mean_ns": (sum / n as u128) as u64,
    })
}

fn build_bench_json_value() -> serde_json::Value {
    let (rb, sb, cli, se2e, le2e) = with_state(|st| {
        (
            st.last_benchmark,
            st.last_save_benchmark,
            st.last_client_rollback_benchmark,
            st.last_save_e2e_benchmark,
            st.last_load_e2e_benchmark,
        )
    });
    let mut map = serde_json::Map::new();
    map.insert("last_benchmark".to_owned(), serde_json::to_value(rb).unwrap_or(serde_json::Value::Null));
    map.insert("last_save_benchmark".to_owned(), serde_json::to_value(sb).unwrap_or(serde_json::Value::Null));
    map.insert(
        "last_client_rollback_benchmark".to_owned(),
        serde_json::to_value(cli).unwrap_or(serde_json::Value::Null),
    );
    map.insert(
        "last_save_e2e_benchmark".to_owned(),
        serde_json::to_value(se2e).unwrap_or(serde_json::Value::Null),
    );
    map.insert(
        "last_load_e2e_benchmark".to_owned(),
        serde_json::to_value(le2e).unwrap_or(serde_json::Value::Null),
    );
    map.insert(
        "bg_disk_persist_last_ns".to_owned(),
        serde_json::Value::from(bg_disk_persist_last_ns()),
    );
    map.insert(
        "bg_disk_persist_in_flight".to_owned(),
        serde_json::Value::from(bg_disk_persist_in_flight() as u64),
    );
    serde_json::Value::Object(map)
}

fn run_in_engine_microbench(game: &mut Game<'_>, iters: usize) -> String {
    let saved = with_state(|st| {
        (
            st.last_benchmark,
            st.last_save_benchmark,
            st.last_client_rollback_benchmark,
            st.last_save_e2e_benchmark,
            st.last_load_e2e_benchmark,
            st.current_slot.clone(),
            st.has_checkpoint,
            st.last_save_tick,
        )
    });

    let bench_slot = "__bench_tmp__";
    let _ = create_slot_checkpoint_on_server_opts(game, None, bench_slot, false);
    for _ in 0..3 {
        let _ = create_slot_checkpoint_on_server_opts(game, None, bench_slot, false);
        let _ = rollback_slot_checkpoint_on_server_opts(game, bench_slot, false);
    }

    let mut idle_f6_ns = Vec::with_capacity(iters);
    let mut idle_f7_ns = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = std::time::Instant::now();
        let _ = create_slot_checkpoint_on_server_opts(game, None, bench_slot, false);
        idle_f6_ns.push(t0.elapsed().as_nanos().min(u64::MAX as u128) as u64);
        let t1 = std::time::Instant::now();
        let _ = rollback_slot_checkpoint_on_server_opts(game, bench_slot, false);
        idle_f7_ns.push(t1.elapsed().as_nanos().min(u64::MAX as u128) as u64);
    }

    let (px, py, pz) = game
        .player
        .as_ref()
        .map(|p| {
            (
                p.position.x.floor() as i32,
                p.position.y.floor() as i32,
                p.position.z.floor() as i32,
            )
        })
        .or_else(|| {
            game.lan.as_ref().and_then(|h| h.hub.guests.first()).map(|g| {
                (
                    g.position[0].floor() as i32,
                    g.position[1].floor() as i32,
                    g.position[2].floor() as i32,
                )
            })
        })
        .unwrap_or((0, 64, 0));
    let min_y = game.world.bottom_y();
    let max_y = min_y + (game.world.layout().sections() as i32 * 16) - 1;
    let by = (py - 1).clamp(min_y, max_y);
    let orig_id = game.world.block(px, by, pz);
    let alt_a = game
        .pack
        .assets
        .registry
        .default_state("minecraft:stone")
        .unwrap_or(BlockStateId(1));
    let alt_b = game
        .pack
        .assets
        .registry
        .default_state("minecraft:dirt")
        .unwrap_or(BlockStateId(2));
    let dirty_id = if orig_id == alt_a { alt_b } else { alt_a };

    let mut dirty1_f6_ns = Vec::with_capacity(iters);
    let mut dirty1_f7_ns = Vec::with_capacity(iters);
    if game.world.chunks.contains_key(&(px >> 4, pz >> 4)) {
        for i in 0..iters {
            let (save_st, mut_st) = if i % 2 == 0 {
                (orig_id, dirty_id)
            } else {
                (dirty_id, orig_id)
            };
            let _ = game.world.set(px, by, pz, save_st);
            let t0 = std::time::Instant::now();
            let _ = create_slot_checkpoint_on_server_opts(game, None, bench_slot, false);
            dirty1_f6_ns.push(t0.elapsed().as_nanos().min(u64::MAX as u128) as u64);

            let _ = game.world.set(px, by, pz, mut_st);
            let t1 = std::time::Instant::now();
            let _ = rollback_slot_checkpoint_on_server_opts(game, bench_slot, false);
            dirty1_f7_ns.push(t1.elapsed().as_nanos().min(u64::MAX as u128) as u64);
        }
        let _ = game.world.set(px, by, pz, orig_id);
    }

    let chunks = game.world.chunks.len();
    let mobs = game.mobs.len();
    delete_slot_snapshot(bench_slot);
    delete_client_slot_snapshot(bench_slot);
    clear_slot_disk_region_files(bench_slot);
    with_state_mut(|st| {
        st.last_benchmark = saved.0;
        st.last_save_benchmark = saved.1;
        st.last_client_rollback_benchmark = saved.2;
        st.last_save_e2e_benchmark = saved.3;
        st.last_load_e2e_benchmark = saved.4;
        st.current_slot = saved.5;
        st.has_checkpoint = saved.6;
        st.last_save_tick = saved.7;
    });

    let mut out = serde_json::Map::new();
    out.insert("iters".to_owned(), serde_json::Value::from(iters as u64));
    out.insert("chunks".to_owned(), serde_json::Value::from(chunks as u64));
    out.insert("mobs".to_owned(), serde_json::Value::from(mobs as u64));
    out.insert("idle_f6_ns".to_owned(), bench_stats_json(&mut idle_f6_ns));
    out.insert("idle_f7_ns".to_owned(), bench_stats_json(&mut idle_f7_ns));
    out.insert("dirty1_f6_ns".to_owned(), bench_stats_json(&mut dirty1_f6_ns));
    out.insert("dirty1_f7_ns".to_owned(), bench_stats_json(&mut dirty1_f7_ns));
    serde_json::to_string(&serde_json::Value::Object(out)).unwrap_or_else(|_| "{}".to_owned())
}

pub fn handle_bench_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    let sub = args.first().copied().unwrap_or("");
    if sub == "--json" || sub == "json" {
        return serde_json::to_string(&build_bench_json_value())
            .unwrap_or_else(|_| "{}".to_owned());
    }
    if sub == "run" {
        if !has_level_4_permission(game, requester) {
            return tr("command.rreturn.no_permission");
        }
        let iters = args
            .get(1)
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(50)
            .clamp(1, 500);
        return run_in_engine_microbench(game, iters);
    }

    let (rb, sb, cli, se2e, le2e) = with_state(|st| {
        (
            st.last_benchmark,
            st.last_save_benchmark,
            st.last_client_rollback_benchmark,
            st.last_save_e2e_benchmark,
            st.last_load_e2e_benchmark,
        )
    });
    if rb.is_none() && sb.is_none() {
        return "[RReturn Benchmark] No checkpoint save or rollback has been executed yet. Usage: /rreturn bench [--json | run [N]]".to_owned();
    }
    let mut out = String::new();
    if let Some(s) = sb {
        out.push_str(&format_save_bench_tree(&s, "LAST SAVE"));
    }
    if let Some(e) = se2e {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!(
            "F6 E2E: {} (ipc: {}, server: {}, client_ui: {}, bg_disk: {})",
            format_ns(e.total_ns),
            format_ns(e.ipc_call_ns),
            format_ns(e.server_ns),
            format_ns(e.client_ns),
            format_ns(bg_disk_persist_last_ns()),
        ));
    }
    if let Some(b) = rb {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format_rollback_bench_tree(&b, "LAST ROLLBACK"));
    }
    if let Some(c) = cli {
        out.push_str(&format!(
            "\nClient Rollback: {} (reset: {}, lookup: {}, scan_swap: {}, ui: {}, swapped: {}, dirtied: {}, delta_cursor: {})",
            format_ns(c.total_ns),
            format_ns(c.reset_ns),
            format_ns(c.lookup_ns),
            format_ns(c.scan_swap_ns),
            format_ns(c.ui_ns),
            c.chunks_swapped,
            c.sections_dirtied,
            c.used_delta_cursor
        ));
    }
    if let Some(e) = le2e {
        out.push_str(&format!(
            "\nF7 E2E: {} (ipc: {}, server: {}, client: {})",
            format_ns(e.total_ns),
            format_ns(e.ipc_call_ns),
            format_ns(e.server_ns),
            format_ns(e.client_ns),
        ));
    }
    out
}

pub fn report_metrics_json(game: &Game<'_>) -> String {
    let (intensity, peak, relax, last_boss) = with_state(|st| {
        (
            st.current_intensity,
            st.peak_intensity,
            st.relax_ticks,
            st.last_boss_death_tick,
        )
    });

    let (player_health, player_food) = game
        .lan
        .as_ref()
        .and_then(|h| h.hub.guests.iter().find(|g| g.placed))
        .map(|g| (g.health, g.food))
        .unwrap_or((20.0, 20));

    let threat_level = (intensity / 10.0).clamp(0.0, 1.0);
    let is_safe = threat_level < 0.25 && player_health >= 15.0;

    let rec = if threat_level > 0.7 || player_health < 6.0 {
        "critical_danger"
    } else if threat_level > 0.25 {
        "combat_active"
    } else {
        "safe_to_save"
    };

    serde_json::to_string_pretty(&serde_json::json!({
        "threat_level": threat_level,
        "combat_intensity": intensity,
        "peak_intensity": peak,
        "relax_ticks": relax,
        "ticks_since_boss_defeat": game.world.game_time - last_boss,
        "player_health": player_health,
        "player_food": player_food,
        "safe_to_save": is_safe,
        "recommended_action": rec,
    }))
    .unwrap_or_else(|_| "{}".to_owned())
}

pub fn report_status_json(game: &Game<'_>) -> String {
    let now = game.world.game_time;
    let online: Vec<u128> = game
        .lan
        .as_ref()
        .map(|h| {
            h.hub
                .guests
                .iter()
                .filter(|g| g.placed)
                .map(|g| g.uuid)
                .collect()
        })
        .unwrap_or_default();

    let (
        has_cp,
        death_rollback,
        last_save,
        anchor_mode,
        cooldown_sec,
        auto_save,
        adaptive,
        save_on_boss_defeat,
        interval_sec,
        intensity,
        peak,
        current_slot,
        scrub_enabled,
    ) = with_state(|st| {
        (
            st.has_checkpoint,
            st.death_rollback,
            st.last_save_tick,
            st.anchor.mode.id(),
            st.anchor.rollback_cooldown_seconds,
            st.auto_save,
            st.adaptive_mode,
            st.save_on_boss_defeat,
            st.fixed_interval_sec,
            st.current_intensity,
            st.peak_intensity,
            st.current_slot.clone(),
            st.scrub_enabled,
        )
    });

    let player_json = game
        .lan
        .as_ref()
        .and_then(|h| h.hub.guests.iter().find(|g| g.placed))
        .map(|g| {
            serde_json::json!({
                "uuid": format!("{:032x}", g.uuid),
                "name": g.name,
                "dimension": g.dimension,
                "position": g.position,
                "health": g.health,
                "food": g.food,
                "game_mode": match g.game_mode {
                    1 => "creative",
                    2 => "adventure",
                    3 => "spectator",
                    _ => "survival",
                },
                "on_ground": g.on_ground,
                "flying": g.abilities.flying,
            })
        });

    let anchors: Vec<String> = with_state(|st| {
        resolve_anchors(&st.anchor, &online, now, None)
            .into_iter()
            .map(|u| format!("{:032x}", u))
            .collect()
    });

    let entities_digest = server_entities_digest(game);
    let mut val = serde_json::json!({
        "rreturn_version": MOD_VERSION,
        "has_checkpoint": has_cp,
        "death_rollback": death_rollback,
        "current_slot": current_slot,
        "game_time": now,
        "day_time": game.world.day_time,
        "clock_frozen": game.clock.frozen(),
        "clock_sprinting": game.clock.sprinting(),
        "det_rng_uniquifier": det_rng_raw_state().1,
        "det_rng_steps": det_rng_step_count(),
        "level_rng": game.world.random.state(),
        "level_rng_gaussian": game.world.random.cached_gaussian().map(f64::to_bits),
        "random_tick_value": game.block_ticks.random_tick_value,
        "loaded_chunks": game.world.chunks.len(),
        "streaming_busy": game.streaming.busy(),
        "view_arriving": game.view_arriving,
        "lit_chunks": game.world.chunks.values().filter(|c| c.lit).count(),
        "server_mobs": game.mobs.len(),
        "server_dropped": game.dropped.len(),
        "server_tnts": game.tnts.len(),
        "server_blocks_queued": game.block_ticks.blocks.all_queued().count(),
        "server_fluids_queued": game.block_ticks.fluids.all_queued().count(),
        "server_entities_digest": entities_digest,
        "last_save_tick": last_save,
        "checkpoint_age_ticks": if has_cp { now - last_save } else { -1 },
        "anchor_mode": anchor_mode,
        "active_anchors": anchors,
        "rollback_cooldown_seconds": cooldown_sec,
        "auto_save": auto_save,
        "adaptive_mode": adaptive,
        "save_on_boss_defeat": save_on_boss_defeat,
        "fixed_interval_seconds": interval_sec,
        "scrub_enabled": scrub_enabled,
        "combat_intensity": intensity,
        "peak_intensity": peak,
        "player": player_json,
        "last_benchmark": with_state(|st| st.last_benchmark),
        "last_save_benchmark": with_state(|st| st.last_save_benchmark),
    });
    if let serde_json::Value::Object(ref mut map) = val {
        let (cli, se2e, le2e) = with_state(|st| {
            (
                st.last_client_rollback_benchmark,
                st.last_save_e2e_benchmark,
                st.last_load_e2e_benchmark,
            )
        });
        map.insert(
            "last_client_rollback_benchmark".to_owned(),
            serde_json::to_value(cli).unwrap_or(serde_json::Value::Null),
        );
        map.insert(
            "last_save_e2e_benchmark".to_owned(),
            serde_json::to_value(se2e).unwrap_or(serde_json::Value::Null),
        );
        map.insert(
            "last_load_e2e_benchmark".to_owned(),
            serde_json::to_value(le2e).unwrap_or(serde_json::Value::Null),
        );
        map.insert(
            "bg_disk_persist_last_ns".to_owned(),
            serde_json::Value::from(bg_disk_persist_last_ns()),
        );
        map.insert(
            "bg_disk_persist_in_flight".to_owned(),
            serde_json::Value::from(bg_disk_persist_in_flight() as u64),
        );
        map.insert(
            "tnt_rng_window_sec".to_owned(),
            serde_json::Value::from(with_state(|st| st.tnt_rng_window_sec)),
        );
    }
    serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned())
}

pub fn report_status(game: &Game<'_>) -> String {
    let online: Vec<u128> = game
        .lan
        .as_ref()
        .map(|h| {
            h.hub
                .guests
                .iter()
                .filter(|g| g.placed)
                .map(|g| g.uuid)
                .collect()
        })
        .unwrap_or_default();
    let now = game.world.game_time;
    with_state(|st| {
        let anchors = resolve_anchors(&st.anchor, &online, now, None);
        let cd_text = if st.anchor.rollback_cooldown_seconds <= 0 {
            "disabled".to_owned()
        } else {
            let rem = st
                .last_rollback_tick
                .map(|last| {
                    (i64::from(st.anchor.rollback_cooldown_seconds) * 20 - (now - last)).max(0) / 20
                })
                .unwrap_or(0);
            format!(
                "{} s (ready in {} s)",
                st.anchor.rollback_cooldown_seconds, rem
            )
        };
        format!(
            "[RReturn] Slot: {} | Key player mode: {} | rollback cooldown: {} | active key players: {} | has_checkpoint: {}",
            st.current_slot,
            st.anchor.mode.id(),
            cd_text,
            anchors.len(),
            st.has_checkpoint
        )
    })
}

pub fn report_scrub_continuity_json(game: &Game<'_>) -> String {
    let hc = game.rreturn_capture_hand_continuity();
    let rm = game.rreturn_capture_remote_mining();

    let mut hand_map = serde_json::Map::new();
    hand_map.insert(
        "swinging".to_owned(),
        serde_json::Value::Bool(hc.swing.current.is_some()),
    );
    hand_map.insert(
        "swing_ticks".to_owned(),
        serde_json::Value::from(hc.swing.ticks),
    );
    hand_map.insert(
        "swing_duration".to_owned(),
        serde_json::Value::from(hc.swing.current.map_or(0, |c| c.duration_ticks)),
    );
    hand_map.insert(
        "swing_anim".to_owned(),
        serde_json::Value::from(hc.swing.animation),
    );
    hand_map.insert(
        "swing_old_anim".to_owned(),
        serde_json::Value::from(hc.swing.old_animation),
    );
    hand_map.insert(
        "height_main".to_owned(),
        serde_json::Value::from(hc.heights.main),
    );
    hand_map.insert(
        "height_old_main".to_owned(),
        serde_json::Value::from(hc.heights.old_main),
    );
    hand_map.insert("sway_x".to_owned(), serde_json::Value::from(hc.sway.x_bob));
    hand_map.insert("sway_x_o".to_owned(), serde_json::Value::from(hc.sway.x_bob_o));
    hand_map.insert("sway_y".to_owned(), serde_json::Value::from(hc.sway.y_bob));
    hand_map.insert("sway_y_o".to_owned(), serde_json::Value::from(hc.sway.y_bob_o));
    hand_map.insert(
        "strength_ticker".to_owned(),
        serde_json::Value::from(hc.hand_strength.ticker),
    );
    hand_map.insert(
        "swap_ticker".to_owned(),
        serde_json::Value::from(hc.hand_strength.swap_ticker),
    );
    hand_map.insert(
        "mining".to_owned(),
        serde_json::Value::Bool(hc.mining.is_some()),
    );
    if let Some((pos, prog, _, ticks)) = hc.mining {
        hand_map.insert("mining_pos".to_owned(), serde_json::json!(pos));
        hand_map.insert("mining_progress".to_owned(), serde_json::Value::from(prog));
        hand_map.insert("mining_ticks".to_owned(), serde_json::Value::from(ticks));
    }
    if let Some(r) = &rm {
        hand_map.insert(
            "remote_is_destroying".to_owned(),
            serde_json::Value::Bool(r.is_destroying),
        );
        if let Some((pos, face, done)) = r.destroying {
            hand_map.insert("remote_pos".to_owned(), serde_json::json!(pos));
            hand_map.insert("remote_face".to_owned(), serde_json::Value::from(face));
            hand_map.insert("remote_done".to_owned(), serde_json::Value::from(done));
        }
    }

    let mut mobs_vec: Vec<_> = game.mobs.iter().collect();
    mobs_vec.sort_by_key(|m| m.id);
    let mobs_json: Vec<serde_json::Value> = mobs_vec
        .into_iter()
        .take(64)
        .map(|m| {
            let mut mm = serde_json::Map::new();
            mm.insert("id".to_owned(), serde_json::Value::from(m.id));
            mm.insert("kind".to_owned(), serde_json::Value::from(m.kind.id.clone()));
            mm.insert(
                "pos".to_owned(),
                serde_json::json!([m.position.x, m.position.y, m.position.z]),
            );
            mm.insert(
                "vel".to_owned(),
                serde_json::json!([m.velocity.x, m.velocity.y, m.velocity.z]),
            );
            mm.insert("age".to_owned(), serde_json::Value::from(m.age));
            mm.insert(
                "limb_pos".to_owned(),
                serde_json::Value::from(m.limb_position),
            );
            mm.insert("limb_speed".to_owned(), serde_json::Value::from(m.limb_speed));
            mm.insert(
                "prev_limb_speed".to_owned(),
                serde_json::Value::from(m.previous_limb_speed),
            );
            mm.insert("body_yaw".to_owned(), serde_json::Value::from(m.body_yaw));
            mm.insert("head_yaw".to_owned(), serde_json::Value::from(m.head_yaw));
            mm.insert(
                "ai_swinging".to_owned(),
                serde_json::Value::Bool(m.ai.swinging),
            );
            mm.insert(
                "ai_swing_time".to_owned(),
                serde_json::Value::from(m.ai.swing_time),
            );
            mm.insert(
                "attack_anim".to_owned(),
                serde_json::Value::from(m.anim.attack_anim),
            );
            mm.insert(
                "attack_anim_o".to_owned(),
                serde_json::Value::from(m.anim.attack_anim_o),
            );
            mm.insert("anim_ticks".to_owned(), serde_json::Value::from(m.extra.anim_ticks));
            serde_json::Value::Object(mm)
        })
        .collect();

    let all_particles: Vec<_> = game.particles.live().collect();
    let skip_particles = all_particles.len().saturating_sub(64);
    let particles_json: Vec<serde_json::Value> = all_particles
        .into_iter()
        .skip(skip_particles)
        .map(|p| {
            serde_json::json!({
                "ty": format!("{:?}", p.ty),
                "pos": p.position,
                "prev": p.previous,
                "vel": p.velocity,
                "age": p.age,
                "lifetime": p.lifetime,
                "on_ground": p.on_ground,
            })
        })
        .collect();

    let effective_tick = if is_scrubbing() {
        get_scrub_info().map_or(game.world.game_time, |(curr, _, _)| curr.round() as i64)
    } else {
        game.world.game_time
    };
    let mut root = serde_json::Map::new();
    root.insert("game_time".to_owned(), serde_json::Value::from(effective_tick));
    root.insert("client_ticks".to_owned(), serde_json::Value::from(game.ticks));
    root.insert("hand".to_owned(), serde_json::Value::Object(hand_map));
    root.insert("mobs".to_owned(), serde_json::Value::Array(mobs_json));
    root.insert(
        "particle_count".to_owned(),
        serde_json::Value::from(game.particles.len()),
    );
    root.insert(
        "particles".to_owned(),
        serde_json::Value::Array(particles_json),
    );
    serde_json::to_string(&serde_json::Value::Object(root)).unwrap_or_else(|_| "{}".to_owned())
}

thread_local! {
    static LAST_COMMIT_CONTINUITY_JSON: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn capture_last_commit_continuity(game: &Game<'_>) {
    if !with_state(|st| st.dev_mode) {
        return;
    }
    let json = report_scrub_continuity_json(game);
    LAST_COMMIT_CONTINUITY_JSON.with(|c| {
        *c.borrow_mut() = Some(json);
    });
}

pub fn last_commit_continuity_json() -> String {
    LAST_COMMIT_CONTINUITY_JSON.with(|c| c.borrow().clone().unwrap_or_else(|| "{}".to_owned()))
}