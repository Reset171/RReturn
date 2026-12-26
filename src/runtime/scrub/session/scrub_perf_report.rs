use super::scrub_perf::*;

pub fn get_perf_report_tree() -> String {
    let guard = match lock_perf_state() {
        Ok(g) => g,
        Err(_) => return "Error locking perf state".to_owned(),
    };
    let s = match guard.as_ref() {
        Some(s) => s,
        None => return "No performance samples recorded yet".to_owned(),
    };

    let mut out = String::new();
    out.push_str("=== RReturn Scrubbing & Timeline Performance Trace Tree ===\n\n");

    let s_tot = s.server_tick.total.avg_ms();
    let s_budget_pct = (s_tot / 50.0) * 100.0;
    out.push_str(&format!(
        "[Phase 1] Live Server Tick (Rate: 20 Hz, Budget: 50.00ms)\n\
         ├── Total Server Tick Overhead: {:.3}ms avg (max: {:.2}ms, min: {:.3}ms) [samples: {}, {:.1}% of tick budget]\n",
        s_tot,
        s.server_tick.total.max_ms(),
        s.server_tick.total.min_ms(),
        s.server_tick.total.count,
        s_budget_pct
    ));

    let pct = |sub: f64, tot: f64| if tot > 0.0 { (sub / tot) * 100.0 } else { 0.0 };

    let raw_ms = s.server_tick.raw_capture.avg_ms();
    out.push_str(&format!(
        "│   ├── raw_capture (Full LevelSnapshot capture): {:.3}ms ({:.1}%)\n",
        raw_ms,
        pct(raw_ms, s_tot)
    ));
    if s.server_tick.raw_chunks.count > 0 {
        let ch_ms = s.server_tick.raw_chunks.avg_ms();
        let mb_ms = s.server_tick.raw_mobs.avg_ms();
        let ent_ms = s.server_tick.raw_entities.avg_ms();
        out.push_str(&format!(
            "│   │   ├── chunks & block_entities clone: {:.3}ms ({:.1}%)\n\
             │   │   ├── mobs deep clone: {:.3}ms ({:.1}%)\n\
             │   │   └── items/orbs/tnts/projectiles clone: {:.3}ms ({:.1}%)\n",
            ch_ms,
            pct(ch_ms, raw_ms),
            mb_ms,
            pct(mb_ms, raw_ms),
            ent_ms,
            pct(ent_ms, raw_ms),
        ));
    }
    let cow_ms = s.server_tick.cow_process.avg_ms();
    out.push_str(&format!(
        "│   ├── cow_process (Chunk diffing, Arc sharing, segment write): {:.3}ms ({:.1}%)\n",
        cow_ms,
        pct(cow_ms, s_tot)
    ));
    let glob_ms = s.server_tick.globals_pack.avg_ms();
    out.push_str(&format!(
        "│   ├── globals_pack (Bossbars, Scoreboard, Sculk, NBT packs): {:.3}ms ({:.1}%)\n",
        glob_ms,
        pct(glob_ms, s_tot)
    ));
    let unl_ms = s.server_tick.unloaded_scan.avg_ms();
    out.push_str(&format!(
        "│   └── unloaded_scan (Unloaded chunks scan & tracking): {:.3}ms ({:.1}%)\n\n",
        unl_ms,
        pct(unl_ms, s_tot)
    ));

    let c_tot = s.client_tick.total.avg_ms();
    out.push_str(&format!(
        "[Phase 2] Live Client Tick (Rate: 20 Hz)\n\
         ├── Total Client Tick Overhead: {:.3}ms avg (max: {:.2}ms, min: {:.3}ms) [samples: {}]\n",
        c_tot,
        s.client_tick.total.max_ms(),
        s.client_tick.total.min_ms(),
        s.client_tick.total.count
    ));
    let pool_ms = s.client_tick.entity_pool.avg_ms();
    out.push_str(&format!(
        "│   ├── entity_pool.observe (PreviewEntityPool cloning): {:.3}ms ({:.1}%)\n",
        pool_ms,
        pct(pool_ms, c_tot)
    ));
    let deltas_ms = s.client_tick.deltas.avg_ms();
    out.push_str(&format!(
        "│   ├── chunk_deltas & dim_snapshots clone: {:.3}ms ({:.1}%)\n",
        deltas_ms,
        pct(deltas_ms, c_tot)
    ));
    let poses_ms = s.client_tick.poses.avg_ms();
    out.push_str(&format!(
        "│   ├── entity_poses (MobPoseRecord & EntityPoseRecord collection): {:.3}ms ({:.1}%)\n",
        poses_ms,
        pct(poses_ms, c_tot)
    ));
    let part_ms = s.client_tick.particles.avg_ms();
    out.push_str(&format!(
        "│   ├── particles (Particle tracking & LZ4/Zlib sealing): {:.3}ms ({:.1}%)\n",
        part_ms,
        pct(part_ms, c_tot)
    ));
    let misc_ms = s.client_tick.misc.avg_ms();
    out.push_str(&format!(
        "│   └── misc (Spawner spins, arm swing, sounds prewarm): {:.3}ms ({:.1}%)\n\n",
        misc_ms,
        pct(misc_ms, c_tot)
    ));

    let f_tot = s.frame_render.total.avg_ms();
    let f_budget_144 = (f_tot / 6.94) * 100.0;
    out.push_str(&format!(
        "[Phase 3] Scrubbing Frame Render (Rate: 60-144 Hz, Budget: 6.94ms @ 144 FPS / 16.6ms @ 60 FPS)\n\
         ├── Total Frame Render Time: {:.3}ms avg (max: {:.2}ms, min: {:.3}ms) [samples: {}, {:.1}% of 144FPS frame budget]\n",
        f_tot,
        s.frame_render.total.max_ms(),
        s.frame_render.total.min_ms(),
        s.frame_render.total.count,
        f_budget_144
    ));
    let f_lookup = s.frame_render.frame_lookup.avg_ms();
    out.push_str(&format!(
        "│   ├── frame_lookup (find_frame_pair & particle decode): {:.3}ms ({:.1}%)\n",
        f_lookup,
        pct(f_lookup, f_tot)
    ));
    let f_clone = s.frame_render.frame_clone.avg_ms();
    out.push_str(&format!(
        "│   ├── frame_cloning (TickHistoryFrame deep clone): {:.3}ms ({:.1}%)\n",
        f_clone,
        pct(f_clone, f_tot)
    ));
    let f_part = s.frame_render.particles_sim.avg_ms();
    out.push_str(&format!(
        "│   ├── particles_sim (interpolate_lossless_particles + particles.tick): {:.3}ms ({:.1}%)\n",
        f_part,
        pct(f_part, f_tot)
    ));
    let f_mob = s.frame_render.mob_lerp.avg_ms();
    out.push_str(&format!(
        "│   ├── mob_lerp (Interpolate poses & apply to live Game.mobs): {:.3}ms ({:.1}%)\n",
        f_mob,
        pct(f_mob, f_tot)
    ));
    let f_block = s.frame_render.block_rewind.avg_ms();
    out.push_str(&format!(
        "│   ├── block_rewind (Coalesced block/section rewind): {:.3}ms ({:.1}%)\n",
        f_block,
        pct(f_block, f_tot)
    ));
    let f_be = s.frame_render.be_anims.avg_ms();
    out.push_str(&format!(
        "│   └── be_anims (Chest lids, spawner spins, moving pistons): {:.3}ms ({:.1}%)\n\n",
        f_be,
        pct(f_be, f_tot)
    ));

    let com_tot = s.commit.total.avg_ms();
    out.push_str(&format!(
        "[Phase 4] Scrub Commit Latency (On releasing U / confirming rewind)\n\
         ├── Total Commit Time: {:.3}ms avg (max: {:.2}ms, min: {:.3}ms) [samples: {}]\n",
        com_tot,
        s.commit.total.max_ms(),
        s.commit.total.min_ms(),
        s.commit.total.count
    ));
    let com_prev = s.commit.preview_pose.avg_ms();
    out.push_str(&format!(
        "│   ├── preview_pose (apply_interpolated_poses_to_game): {:.3}ms ({:.1}%)\n",
        com_prev,
        pct(com_prev, com_tot)
    ));
    let com_mat = s.commit.materialize.avg_ms();
    out.push_str(&format!(
        "│   ├── materialize_server_scrub (Segment CoW replay): {:.3}ms ({:.1}%)\n",
        com_mat,
        pct(com_mat, com_tot)
    ));
    let com_s_rb = s.commit.server_rollback.avg_ms();
    out.push_str(&format!(
        "│   ├── server_rollback (apply_timeline_snapshot_on_server): {:.3}ms ({:.1}%)\n",
        com_s_rb,
        pct(com_s_rb, com_tot)
    ));
    let com_srv_ov = s.commit.server_call_overhead.avg_ms();
    out.push_str(&format!(
        "│   ├── server_call_overhead (IPC / truncate / fence send): {:.3}ms ({:.1}%)\n",
        com_srv_ov,
        pct(com_srv_ov, com_tot)
    ));
    let com_fence = s.commit.fence_drain.avg_ms();
    out.push_str(&format!(
        "│   ├── fence_drain (rreturn_drain_remote_until_fence): {:.3}ms ({:.1}%)\n",
        com_fence,
        pct(com_fence, com_tot)
    ));
    let com_c_rb = s.commit.client_rollback.avg_ms();
    out.push_str(&format!(
        "│   ├── client_rollback (apply_client_level_rollback section diffs): {:.3}ms ({:.1}%)\n",
        com_c_rb,
        pct(com_c_rb, com_tot)
    ));
    let com_ui = s.commit.client_ui.avg_ms();
    out.push_str(&format!(
        "│   ├── client_ui (restore_client_ui_on_rollback): {:.3}ms ({:.1}%)\n",
        com_ui,
        pct(com_ui, com_tot)
    ));
    let com_clean = s.commit.cleanup.avg_ms();
    out.push_str(&format!(
        "│   └── cleanup (unfreeze / ring trim / release_free_memory): {:.3}ms ({:.1}%)\n\n",
        com_clean,
        pct(com_clean, com_tot)
    ));

    let rrtl = rrtl_memory_stats();
    let res_mb = horizon_threads::process_memory::resident_bytes()
        .map(|b| b as f64 / 1_048_576.0)
        .unwrap_or(0.0);
    let live_mb = horizon_threads::allocator_stats::live_bytes()
        .map(|b| b as f64 / 1_048_576.0)
        .unwrap_or(0.0);
    let (commit, peak) = horizon_threads::allocator_commit();
    out.push_str(&format!(
        "[Phase 5] RRTL Memory & Mimalloc Allocator\n\
         ├── Process RSS: {:.1} MB | mimalloc live: {:.1} MB | commit: {:.1} MB (peak: {:.1} MB)\n\
         ├── RRTL Branch: #{} (total branches: {}, spilled blobs: {})\n\
         ├── RRTL Server Stream: ram={:.2} MB | disk={:.2} MB | raw={:.2} MB | sealed_segs={}\n\
         └── RRTL Client Stream: ram={:.2} MB | disk={:.2} MB | raw={:.2} MB | sealed_segs={}\n",
        res_mb,
        live_mb,
        commit as f64 / 1_048_576.0,
        peak as f64 / 1_048_576.0,
        rrtl.active_branch_id,
        rrtl.branch_count,
        rrtl.spilled_blobs,
        rrtl.server_ram_bytes as f64 / 1_048_576.0,
        rrtl.server_disk_bytes as f64 / 1_048_576.0,
        rrtl.server_raw_bytes as f64 / 1_048_576.0,
        rrtl.server_sealed_segments,
        rrtl.client_ram_bytes as f64 / 1_048_576.0,
        rrtl.client_disk_bytes as f64 / 1_048_576.0,
        rrtl.client_raw_bytes as f64 / 1_048_576.0,
        rrtl.client_sealed_segments,
    ));
    let mem_summary = get_server_journal_mem_summary();
    if !mem_summary.is_empty() {
        out.push_str(&mem_summary);
    }
    let cli_summary = get_client_ring_mem_summary();
    if !cli_summary.is_empty() {
        out.push_str(&cli_summary);
    }

    out
}

pub fn get_perf_report_json() -> String {
    let guard = match lock_perf_state() {
        Ok(g) => g,
        Err(_) => return "{}".to_owned(),
    };
    let s = match guard.as_ref() {
        Some(s) => s,
        None => return "{}".to_owned(),
    };

    serde_json::json!({
        "server_tick": {
            "count": s.server_tick.total.count,
            "avg_ms": s.server_tick.total.avg_ms(),
            "max_ms": s.server_tick.total.max_ms(),
            "min_ms": s.server_tick.total.min_ms(),
            "unloaded_scan_ms": s.server_tick.unloaded_scan.avg_ms(),
            "raw_capture_ms": s.server_tick.raw_capture.avg_ms(),
            "raw_chunks_ms": s.server_tick.raw_chunks.avg_ms(),
            "raw_mobs_ms": s.server_tick.raw_mobs.avg_ms(),
            "raw_entities_ms": s.server_tick.raw_entities.avg_ms(),
            "globals_pack_ms": s.server_tick.globals_pack.avg_ms(),
            "cow_process_ms": s.server_tick.cow_process.avg_ms(),
        },
        "client_tick": {
            "count": s.client_tick.total.count,
            "avg_ms": s.client_tick.total.avg_ms(),
            "max_ms": s.client_tick.total.max_ms(),
            "min_ms": s.client_tick.total.min_ms(),
            "deltas_ms": s.client_tick.deltas.avg_ms(),
            "entity_pool_ms": s.client_tick.entity_pool.avg_ms(),
            "poses_ms": s.client_tick.poses.avg_ms(),
            "particles_ms": s.client_tick.particles.avg_ms(),
            "misc_ms": s.client_tick.misc.avg_ms(),
        },
        "frame_render": {
            "count": s.frame_render.total.count,
            "avg_ms": s.frame_render.total.avg_ms(),
            "max_ms": s.frame_render.total.max_ms(),
            "min_ms": s.frame_render.total.min_ms(),
            "frame_lookup_ms": s.frame_render.frame_lookup.avg_ms(),
            "frame_clone_ms": s.frame_render.frame_clone.avg_ms(),
            "mob_lerp_ms": s.frame_render.mob_lerp.avg_ms(),
            "particles_sim_ms": s.frame_render.particles_sim.avg_ms(),
            "block_rewind_ms": s.frame_render.block_rewind.avg_ms(),
            "be_anims_ms": s.frame_render.be_anims.avg_ms(),
        },
        "commit": {
            "count": s.commit.total.count,
            "avg_ms": s.commit.total.avg_ms(),
            "max_ms": s.commit.total.max_ms(),
            "min_ms": s.commit.total.min_ms(),
            "preview_pose_ms": s.commit.preview_pose.avg_ms(),
            "materialize_ms": s.commit.materialize.avg_ms(),
            "server_rollback_ms": s.commit.server_rollback.avg_ms(),
            "server_call_overhead_ms": s.commit.server_call_overhead.avg_ms(),
            "fence_drain_ms": s.commit.fence_drain.avg_ms(),
            "client_rollback_ms": s.commit.client_rollback.avg_ms(),
            "client_ui_ms": s.commit.client_ui.avg_ms(),
            "cleanup_ms": s.commit.cleanup.avg_ms(),
        }
    }).to_string()
}
