use super::rrtl::*;
use super::types::diag_logs_enabled;
use std::sync::{Mutex, OnceLock};

static SERVER_JOURNAL_MEM_SUMMARY: OnceLock<Mutex<String>> = OnceLock::new();
static CLIENT_RING_MEM_SUMMARY: OnceLock<Mutex<String>> = OnceLock::new();

pub fn set_server_journal_mem_summary(summary: String) {
    if let Ok(mut g) = SERVER_JOURNAL_MEM_SUMMARY
        .get_or_init(|| Mutex::new(String::new()))
        .lock()
    {
        *g = summary;
    }
}

pub fn get_server_journal_mem_summary() -> String {
    SERVER_JOURNAL_MEM_SUMMARY
        .get_or_init(|| Mutex::new(String::new()))
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

pub fn set_client_ring_mem_summary(summary: String) {
    if let Ok(mut g) = CLIENT_RING_MEM_SUMMARY
        .get_or_init(|| Mutex::new(String::new()))
        .lock()
    {
        *g = summary;
    }
}

pub fn get_client_ring_mem_summary() -> String {
    CLIENT_RING_MEM_SUMMARY
        .get_or_init(|| Mutex::new(String::new()))
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

#[derive(Default, Clone)]
pub struct SubCounter {
    pub count: u64,
    pub total_us: u64,
    pub max_us: u64,
    pub min_us: u64,
}

impl SubCounter {
    pub fn record(&mut self, us: u64) {
        self.count += 1;
        self.total_us += us;
        self.max_us = self.max_us.max(us);
        if self.min_us == 0 || us < self.min_us {
            self.min_us = us;
        }
    }

    pub fn avg_ms(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            (self.total_us as f64 / self.count as f64) / 1000.0
        }
    }

    pub fn max_ms(&self) -> f64 {
        self.max_us as f64 / 1000.0
    }

    pub fn min_ms(&self) -> f64 {
        self.min_us as f64 / 1000.0
    }
}

#[derive(Default)]
pub struct ServerTickPerf {
    pub total: SubCounter,
    pub unloaded_scan: SubCounter,
    pub raw_capture: SubCounter,
    pub raw_chunks: SubCounter,
    pub raw_mobs: SubCounter,
    pub raw_entities: SubCounter,
    pub globals_pack: SubCounter,
    pub cow_process: SubCounter,
}

#[derive(Default)]
pub struct ClientTickPerf {
    pub total: SubCounter,
    pub deltas: SubCounter,
    pub entity_pool: SubCounter,
    pub poses: SubCounter,
    pub particles: SubCounter,
    pub misc: SubCounter,
}

#[derive(Default)]
pub struct FrameRenderPerf {
    pub total: SubCounter,
    pub frame_lookup: SubCounter,
    pub frame_clone: SubCounter,
    pub mob_lerp: SubCounter,
    pub particles_sim: SubCounter,
    pub block_rewind: SubCounter,
    pub be_anims: SubCounter,
}

#[derive(Default)]
pub struct CommitPerf {
    pub total: SubCounter,
    pub preview_pose: SubCounter,
    pub materialize: SubCounter,
    pub server_rollback: SubCounter,
    pub server_call_overhead: SubCounter,
    pub fence_drain: SubCounter,
    pub client_rollback: SubCounter,
    pub client_ui: SubCounter,
    pub cleanup: SubCounter,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StatmMem {
    pub vmsize_kb: u64,
    pub vmrss_kb: u64,
}

impl StatmMem {
    pub fn current() -> Self {
        if !diag_logs_enabled() {
            return StatmMem::default();
        }
        if let Ok(s) = std::fs::read_to_string("/proc/self/statm") {
            let mut parts = s.split_ascii_whitespace();
            if let (Some(size_str), Some(rss_str)) = (parts.next(), parts.next()) {
                if let (Ok(pages), Ok(rss)) = (size_str.parse::<u64>(), rss_str.parse::<u64>()) {
                    return StatmMem {
                        vmsize_kb: pages * 4,
                        vmrss_kb: rss * 4,
                    };
                }
            }
        }
        StatmMem::default()
    }

    pub fn delta_rss_kb(&self, before: &StatmMem) -> i64 {
        self.vmrss_kb as i64 - before.vmrss_kb as i64
    }

    pub fn delta_size_kb(&self, before: &StatmMem) -> i64 {
        self.vmsize_kb as i64 - before.vmsize_kb as i64
    }
}

#[derive(Default, Clone)]
pub struct MemBucketAcc {
    pub delta_rss_kb: i64,
    pub delta_size_kb: i64,
    pub count: u64,
}

impl MemBucketAcc {
    pub fn add(&mut self, rss_kb: i64, size_kb: i64) {
        self.delta_rss_kb += rss_kb;
        self.delta_size_kb += size_kb;
        self.count += 1;
    }

    pub fn reset(&mut self) {
        self.delta_rss_kb = 0;
        self.delta_size_kb = 0;
        self.count = 0;
    }

    pub fn mb_rss(&self) -> f64 {
        self.delta_rss_kb as f64 / 1024.0
    }

    pub fn mb_size(&self) -> f64 {
        self.delta_size_kb as f64 / 1024.0
    }
}

#[derive(Default)]
pub struct ScrubMemDiagnostics {
    pub window_ticks: u32,
    pub window_start_tick: i64,
    pub window_start_mem: Option<StatmMem>,
    pub last_server_tick_end_mem: Option<StatmMem>,

    pub outside_rreturn: MemBucketAcc,
    pub server_unloaded: MemBucketAcc,
    pub server_globals: MemBucketAcc,
    pub server_cow_chunks: MemBucketAcc,
    pub server_cow_block_entities: MemBucketAcc,
    pub server_cow_mobs: MemBucketAcc,
    pub server_cow_persist: MemBucketAcc,
    pub server_cow_ticks: MemBucketAcc,
    pub server_cow_other: MemBucketAcc,
    pub client_record_tick: MemBucketAcc,

    pub baselines_count: usize,
    pub history_entries_count: usize,
    pub cow_chunks_total: usize,
    pub cow_chunks_changes: usize,
    pub be_total: usize,
    pub be_cloned_ticks: u32,
    pub mobs_count: usize,
    pub persist_raw_count: usize,
    pub client_frames: usize,
    pub client_particles: usize,
}

pub fn append_diag_log(text: &str) {
    use std::fs::OpenOptions;
    use std::io::Write;
    let _ = std::fs::create_dir_all("logs/rreturn");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open("logs/rreturn/rreturn.log") {
        let _ = writeln!(f, "{}", text);
    }
    log::info!("{}", text);
}

pub fn log_mem_alert(tick: i64, step: &str, delta_rss_kb: i64, current_mem: StatmMem, details: &str) {
    let msg = format!(
        "[RRETURN MEM SPIKE] Tick {}: {} spiked +{:.2} MB RSS (Current VmRSS: {:.1} MB, VmSize: {:.1} MB) | {}",
        tick,
        step,
        delta_rss_kb as f64 / 1024.0,
        current_mem.vmrss_kb as f64 / 1024.0,
        current_mem.vmsize_kb as f64 / 1024.0,
        details
    );
    append_diag_log(&msg);
}

pub fn flush_window_summary(d: &mut ScrubMemDiagnostics, current_tick: i64, cur_mem: StatmMem) {
    if d.window_ticks == 0 {
        return;
    }
    let start_mem = d.window_start_mem.unwrap_or(cur_mem);
    let total_rss_delta_mb = cur_mem.delta_rss_kb(&start_mem) as f64 / 1024.0;
    let total_size_delta_mb = cur_mem.delta_size_kb(&start_mem) as f64 / 1024.0;
    let mi_live_mb = horizon_threads::allocator_stats::live_bytes()
        .map(|b| b as f64 / 1_048_576.0)
        .unwrap_or(0.0);
    let (mi_commit, _) = horizon_threads::allocator_commit();
    let mi_commit_mb = mi_commit as f64 / 1_048_576.0;
    let rrtl = rrtl_memory_stats();
    let mob_ratio = if rrtl.server_ram_bytes + rrtl.server_disk_bytes > 0 {
        rrtl.server_raw_bytes as f64 / (rrtl.server_ram_bytes + rrtl.server_disk_bytes) as f64
    } else {
        1.0
    };

    let summary = format!(
        "[RRETURN MEM SUMMARY] Ticks {}..{} ({} ticks) | VmRSS: {:.1} MB ({:+.1} MB) | mi_live: {:.1} MB | mi_commit: {:.1} MB | VmSize: {:.1} MB ({:+.1} MB)\n\
         ├── RRTL (branch #{} / {} branches): srv_ram={:.2} MB, srv_disk={:.2} MB ({:.1}x, {} segs) | cli_ram={:.2} MB, cli_disk={:.2} MB ({} segs, {} spills)\n\
         ├── outside_rreturn:       {:+.2} MB RSS ({:+.2} MB size)\n\
         ├── server.unloaded:       {:+.2} MB RSS (baselines: {}, history: {})\n\
         ├── server.globals:        {:+.2} MB RSS (raw persist: {})\n\
         ├── server.cow.chunks:     {:+.2} MB RSS (live: {}, changes: {})\n\
         ├── server.cow.block_ents: {:+.2} MB RSS (changed: {}, dirty {}/{} ticks)\n\
         ├── server.cow.mobs:       {:+.2} MB RSS (changed: {})\n\
         ├── server.cow.persist:    {:+.2} MB RSS\n\
         ├── server.cow.ticks:      {:+.2} MB RSS\n\
         ├── server.cow.other:      {:+.2} MB RSS\n\
         └── client.record_tick:    {:+.2} MB RSS (frames: {}, particles: {})",
        d.window_start_tick,
        current_tick,
        d.window_ticks,
        cur_mem.vmrss_kb as f64 / 1024.0,
        total_rss_delta_mb,
        mi_live_mb,
        mi_commit_mb,
        cur_mem.vmsize_kb as f64 / 1024.0,
        total_size_delta_mb,
        rrtl.active_branch_id,
        rrtl.branch_count,
        rrtl.server_ram_bytes as f64 / 1_048_576.0,
        rrtl.server_disk_bytes as f64 / 1_048_576.0,
        mob_ratio,
        rrtl.server_sealed_segments,
        rrtl.client_ram_bytes as f64 / 1_048_576.0,
        rrtl.client_disk_bytes as f64 / 1_048_576.0,
        rrtl.client_sealed_segments,
        rrtl.spilled_blobs,
        d.outside_rreturn.mb_rss(),
        d.outside_rreturn.mb_size(),
        d.server_unloaded.mb_rss(),
        d.baselines_count,
        d.history_entries_count,
        d.server_globals.mb_rss(),
        d.persist_raw_count,
        d.server_cow_chunks.mb_rss(),
        d.cow_chunks_total,
        d.cow_chunks_changes,
        d.server_cow_block_entities.mb_rss(),
        d.be_total,
        d.be_cloned_ticks,
        d.window_ticks,
        d.server_cow_mobs.mb_rss(),
        d.mobs_count,
        d.server_cow_persist.mb_rss(),
        d.server_cow_ticks.mb_rss(),
        d.server_cow_other.mb_rss(),
        d.client_record_tick.mb_rss(),
        d.client_frames,
        d.client_particles,
    );

    append_diag_log(&summary);

    d.window_ticks = 0;
    d.window_start_tick = current_tick;
    d.window_start_mem = Some(cur_mem);
    d.outside_rreturn.reset();
    d.server_unloaded.reset();
    d.server_globals.reset();
    d.server_cow_chunks.reset();
    d.server_cow_block_entities.reset();
    d.server_cow_mobs.reset();
    d.server_cow_persist.reset();
    d.server_cow_ticks.reset();
    d.server_cow_other.reset();
    d.client_record_tick.reset();
    d.be_cloned_ticks = 0;
}

#[derive(Default)]
pub struct ScrubPerfState {
    pub server_tick: ServerTickPerf,
    pub client_tick: ClientTickPerf,
    pub frame_render: FrameRenderPerf,
    pub commit: CommitPerf,
    pub mem_diag: ScrubMemDiagnostics,
}

static PERF_STATE: Mutex<Option<ScrubPerfState>> = Mutex::new(None);

fn with_perf<F: FnOnce(&mut ScrubPerfState)>(f: F) {
    if let Ok(mut guard) = PERF_STATE.lock() {
        let state = guard.get_or_insert_with(ScrubPerfState::default);
        f(state);
    }
}

pub fn record_server_tick_perf(
    total_us: u64,
    unloaded_us: u64,
    raw_capture_us: u64,
    globals_us: u64,
    cow_us: u64,
) {
    with_perf(|s| {
        s.server_tick.total.record(total_us);
        s.server_tick.unloaded_scan.record(unloaded_us);
        s.server_tick.raw_capture.record(raw_capture_us);
        s.server_tick.globals_pack.record(globals_us);
        s.server_tick.cow_process.record(cow_us);
    });
}

pub fn record_raw_capture_sub_perf(chunks_us: u64, mobs_us: u64, entities_us: u64) {
    with_perf(|s| {
        s.server_tick.raw_chunks.record(chunks_us);
        s.server_tick.raw_mobs.record(mobs_us);
        s.server_tick.raw_entities.record(entities_us);
    });
}

pub fn record_client_tick_perf(
    total_us: u64,
    deltas_us: u64,
    entity_pool_us: u64,
    poses_us: u64,
    particles_us: u64,
    misc_us: u64,
) {
    with_perf(|s| {
        s.client_tick.total.record(total_us);
        s.client_tick.deltas.record(deltas_us);
        s.client_tick.entity_pool.record(entity_pool_us);
        s.client_tick.poses.record(poses_us);
        s.client_tick.particles.record(particles_us);
        s.client_tick.misc.record(misc_us);
    });
}

pub fn record_frame_render_perf(
    total_us: u64,
    frame_lookup_us: u64,
    frame_clone_us: u64,
    mob_lerp_us: u64,
    particles_sim_us: u64,
    block_rewind_us: u64,
    be_anims_us: u64,
) {
    with_perf(|s| {
        s.frame_render.total.record(total_us);
        s.frame_render.frame_lookup.record(frame_lookup_us);
        s.frame_render.frame_clone.record(frame_clone_us);
        s.frame_render.mob_lerp.record(mob_lerp_us);
        s.frame_render.particles_sim.record(particles_sim_us);
        s.frame_render.block_rewind.record(block_rewind_us);
        s.frame_render.be_anims.record(be_anims_us);
    });
}

pub fn record_commit_perf(
    total_us: u64,
    preview_pose_us: u64,
    mat_us: u64,
    server_rb_us: u64,
    server_call_overhead_us: u64,
    fence_drain_us: u64,
    client_rb_us: u64,
    client_ui_us: u64,
    cleanup_us: u64,
) {
    with_perf(|s| {
        s.commit.total.record(total_us);
        s.commit.preview_pose.record(preview_pose_us);
        s.commit.materialize.record(mat_us);
        s.commit.server_rollback.record(server_rb_us);
        s.commit.server_call_overhead.record(server_call_overhead_us);
        s.commit.fence_drain.record(fence_drain_us);
        s.commit.client_rollback.record(client_rb_us);
        s.commit.client_ui.record(client_ui_us);
        s.commit.cleanup.record(cleanup_us);
    });
}

pub fn record_mem_server_tick_start(now_tick: i64) -> StatmMem {
    if !diag_logs_enabled() {
        return StatmMem::default();
    }
    let m = StatmMem::current();
    with_perf(|s| {
        let d = &mut s.mem_diag;
        if d.window_start_mem.is_none() {
            d.window_start_mem = Some(m);
            d.window_start_tick = now_tick;
        }
        if let Some(last_end) = d.last_server_tick_end_mem {
            let delta_rss = m.delta_rss_kb(&last_end);
            let delta_size = m.delta_size_kb(&last_end);
            d.outside_rreturn.add(delta_rss, delta_size);
            if delta_rss > 2048 {
                log_mem_alert(
                    now_tick,
                    "outside_rreturn (Horizon engine between server ticks)",
                    delta_rss,
                    m,
                    &format!("delta_size: {:+.2} MB", delta_size as f64 / 1024.0),
                );
            }
        }
    });
    m
}

pub fn record_mem_unloaded(
    now_tick: i64,
    m0: StatmMem,
    m1: StatmMem,
    baselines: usize,
    history: usize,
) {
    if !diag_logs_enabled() {
        return;
    }
    let delta_rss = m1.delta_rss_kb(&m0);
    let delta_size = m1.delta_size_kb(&m0);
    with_perf(|s| {
        let d = &mut s.mem_diag;
        d.server_unloaded.add(delta_rss, delta_size);
        d.baselines_count = baselines;
        d.history_entries_count = history;
        if delta_rss > 2048 {
            log_mem_alert(
                now_tick,
                "server.unloaded_observe",
                delta_rss,
                m1,
                &format!("baselines: {}, history: {}", baselines, history),
            );
        }
    });
}

pub fn record_mem_globals(
    now_tick: i64,
    m0: StatmMem,
    m1: StatmMem,
    guests: usize,
    persist_raw: usize,
) {
    if !diag_logs_enabled() {
        return;
    }
    let delta_rss = m1.delta_rss_kb(&m0);
    let delta_size = m1.delta_size_kb(&m0);
    with_perf(|s| {
        let d = &mut s.mem_diag;
        d.server_globals.add(delta_rss, delta_size);
        d.persist_raw_count = persist_raw;
        if delta_rss > 2048 {
            log_mem_alert(
                now_tick,
                "server.guests_and_globals",
                delta_rss,
                m1,
                &format!("guests: {}, raw: {}", guests, persist_raw),
            );
        }
    });
}

pub fn record_mem_cow_chunks(
    now_tick: i64,
    m0: StatmMem,
    m1: StatmMem,
    total: usize,
    changes: usize,
) {
    if !diag_logs_enabled() {
        return;
    }
    let delta_rss = m1.delta_rss_kb(&m0);
    let delta_size = m1.delta_size_kb(&m0);
    with_perf(|s| {
        let d = &mut s.mem_diag;
        d.server_cow_chunks.add(delta_rss, delta_size);
        d.cow_chunks_total = total;
        d.cow_chunks_changes = changes;
        if delta_rss > 2048 {
            log_mem_alert(
                now_tick,
                "server.cow_chunks",
                delta_rss,
                m1,
                &format!("live: {}, changes: {}", total, changes),
            );
        }
    });
}

pub fn record_mem_cow_be(
    now_tick: i64,
    m0: StatmMem,
    m1: StatmMem,
    be_count: usize,
    be_dirty: bool,
) {
    if !diag_logs_enabled() {
        return;
    }
    let delta_rss = m1.delta_rss_kb(&m0);
    let delta_size = m1.delta_size_kb(&m0);
    with_perf(|s| {
        let d = &mut s.mem_diag;
        d.server_cow_block_entities.add(delta_rss, delta_size);
        d.be_total = be_count;
        if be_dirty {
            d.be_cloned_ticks += 1;
        }
        if delta_rss > 2048 {
            log_mem_alert(
                now_tick,
                "server.cow_block_entities",
                delta_rss,
                m1,
                &format!("be_count: {}, be_dirty: {}", be_count, be_dirty),
            );
        }
    });
}

pub fn record_mem_cow_mobs(now_tick: i64, m0: StatmMem, m1: StatmMem, mobs_count: usize) {
    if !diag_logs_enabled() {
        return;
    }
    let delta_rss = m1.delta_rss_kb(&m0);
    let delta_size = m1.delta_size_kb(&m0);
    with_perf(|s| {
        let d = &mut s.mem_diag;
        d.server_cow_mobs.add(delta_rss, delta_size);
        d.mobs_count = mobs_count;
        if delta_rss > 2048 {
            log_mem_alert(
                now_tick,
                "server.cow_mobs",
                delta_rss,
                m1,
                &format!("mobs: {}", mobs_count),
            );
        }
    });
}

pub fn record_mem_cow_persist(now_tick: i64, m0: StatmMem, m1: StatmMem, raw_count: usize) {
    if !diag_logs_enabled() {
        return;
    }
    let delta_rss = m1.delta_rss_kb(&m0);
    let delta_size = m1.delta_size_kb(&m0);
    with_perf(|s| {
        let d = &mut s.mem_diag;
        d.server_cow_persist.add(delta_rss, delta_size);
        if delta_rss > 2048 {
            log_mem_alert(
                now_tick,
                "server.cow_persist",
                delta_rss,
                m1,
                &format!("raw: {}", raw_count),
            );
        }
    });
}

pub fn record_mem_cow_ticks(now_tick: i64, m0: StatmMem, m1: StatmMem, ticks_count: usize) {
    if !diag_logs_enabled() {
        return;
    }
    let delta_rss = m1.delta_rss_kb(&m0);
    let delta_size = m1.delta_size_kb(&m0);
    with_perf(|s| {
        let d = &mut s.mem_diag;
        d.server_cow_ticks.add(delta_rss, delta_size);
        if delta_rss > 2048 {
            log_mem_alert(
                now_tick,
                "server.cow_chunk_ticks",
                delta_rss,
                m1,
                &format!("ticks: {}", ticks_count),
            );
        }
    });
}

pub fn record_mem_cow_other(now_tick: i64, m0: StatmMem, m1: StatmMem) {
    if !diag_logs_enabled() {
        return;
    }
    let delta_rss = m1.delta_rss_kb(&m0);
    let delta_size = m1.delta_size_kb(&m0);
    with_perf(|s| {
        let d = &mut s.mem_diag;
        d.server_cow_other.add(delta_rss, delta_size);
        if delta_rss > 2048 {
            log_mem_alert(now_tick, "server.cow_other", delta_rss, m1, "");
        }
    });
}

pub fn record_mem_client_tick(
    now_tick: i64,
    m0: StatmMem,
    m1: StatmMem,
    frames: usize,
    particles: usize,
) {
    if !diag_logs_enabled() {
        return;
    }
    let delta_rss = m1.delta_rss_kb(&m0);
    let delta_size = m1.delta_size_kb(&m0);
    with_perf(|s| {
        let d = &mut s.mem_diag;
        d.client_record_tick.add(delta_rss, delta_size);
        d.client_frames = frames;
        d.client_particles = particles;
        if delta_rss > 2048 {
            log_mem_alert(
                now_tick,
                "client.record_tick",
                delta_rss,
                m1,
                &format!("frames: {}, particles: {}", frames, particles),
            );
        }
    });
}

pub fn record_mem_server_tick_end(now_tick: i64, m_end: StatmMem) {
    if !diag_logs_enabled() {
        return;
    }
    with_perf(|s| {
        let d = &mut s.mem_diag;
        d.last_server_tick_end_mem = Some(m_end);
        d.window_ticks += 1;
        if d.window_ticks >= 20 {
            flush_window_summary(d, now_tick, m_end);
        }
    });
}

pub fn reset_perf() {
    if let Ok(mut guard) = PERF_STATE.lock() {
        *guard = Some(ScrubPerfState::default());
    }
}


pub fn lock_perf_state() -> std::sync::LockResult<std::sync::MutexGuard<'static, Option<ScrubPerfState>>> {
    PERF_STATE.lock()
}
