use super::types::*;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, OnceLock};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    FlushSave = 0,
    HydrateSnapshot = 1,
    RestoreDiskFiles = 2,
    SaveDirStreaming = 3,
    PlayersOnline = 4,
    ServerGlobals = 5,
    Bosses = 6,
    FutureMca = 7,
    ChunkBlocks = 8,
    ChunkBeLoad = 9,
    SpawnNbt = 10,
    ClientSnapUpdate = 11,
    CapturePlayers = 12,
    CaptureGlobals = 13,
    CaptureRaids = 14,
    CaptureWorldState = 15,
    CaptureChunks = 16,
    BlockTicks = 17,
    SculkReset = 18,
    QueueDiskPersist = 19,
}

const PHASE_COUNT: usize = 20;

pub fn format_ns(ns: u64) -> String {
    if ns < 1_000 {
        format!("{ns} ns")
    } else if ns < 1_000_000 {
        format!("{:.2} µs", ns as f64 / 1_000.0)
    } else {
        format!("{:.3} ms", ns as f64 / 1_000_000.0)
    }
}

#[derive(Clone, Debug)]
pub struct BenchmarkData {
    pub open: bool,
    pub is_rollback: bool,
    pub title: String,
    pub start_time: Option<Instant>,
    pub start_tick: i64,
    pub nanos: [u64; PHASE_COUNT],
    pub counts: [u32; PHASE_COUNT],
    pub blocks_changed: usize,
    pub chunks: usize,
    pub mobs: usize,
    pub players: usize,
    pub last_report: String,
}

impl Default for BenchmarkData {
    fn default() -> Self {
        Self {
            open: false,
            is_rollback: false,
            title: String::new(),
            start_time: None,
            start_tick: 0,
            nanos: [0; PHASE_COUNT],
            counts: [0; PHASE_COUNT],
            blocks_changed: 0,
            chunks: 0,
            mobs: 0,
            players: 0,
            last_report: String::new(),
        }
    }
}

std::thread_local! {
    static BENCHMARK: RefCell<BenchmarkData> = RefCell::new(BenchmarkData::default());
    static STAGED_HYDRATE: RefCell<Option<(Instant, u64)>> = const { RefCell::new(None) };
}

pub fn bench_stage_hydrate(start: Instant, nanos: u64) {
    STAGED_HYDRATE.with(|cell| {
        *cell.borrow_mut() = Some((start, nanos));
    });
}

pub fn bench_phase_ns(phase: Phase) -> u64 {
    BENCHMARK.with(|cell| cell.borrow().nanos[phase as usize])
}

pub fn bench_phase_ms(phase: Phase) -> f64 {
    bench_phase_ns(phase) as f64 / 1_000_000.0
}

pub fn bench_begin_fast(is_rollback: bool, current_tick: i64) {
    let staged = if is_rollback {
        STAGED_HYDRATE.with(|cell| cell.borrow_mut().take())
    } else {
        None
    };
    BENCHMARK.with(|cell| {
        let mut b = cell.borrow_mut();
        b.open = true;
        b.is_rollback = is_rollback;
        b.title.clear();
        b.start_tick = current_tick;
        b.nanos = [0; PHASE_COUNT];
        b.counts = [0; PHASE_COUNT];
        b.blocks_changed = 0;
        b.chunks = 0;
        b.mobs = 0;
        b.players = 0;
        if let Some((orig_start, h_nanos)) = staged {
            b.start_time = Some(orig_start);
            b.nanos[Phase::HydrateSnapshot as usize] = h_nanos;
            b.counts[Phase::HydrateSnapshot as usize] = 1;
        } else {
            b.start_time = Some(Instant::now());
        }
    });
}

pub fn bench_begin(title: &str, current_tick: i64) {
    let is_rollback = title.starts_with("ROLLBACK");
    bench_begin_fast(is_rollback, current_tick);
    if !title.is_empty() {
        BENCHMARK.with(|cell| {
            let mut b = cell.borrow_mut();
            b.title.clear();
            b.title.push_str(title);
        });
    }
}

pub fn bench_add_ns(phase: Phase, elapsed_ns: u64) {
    BENCHMARK.with(|cell| {
        let mut b = cell.borrow_mut();
        if b.open {
            let idx = phase as usize;
            if idx < PHASE_COUNT {
                b.nanos[idx] = b.nanos[idx].saturating_add(elapsed_ns);
                b.counts[idx] = b.counts[idx].saturating_add(1);
            }
        }
    });
}

pub fn bench_accum(phase: Phase, phase_start: Instant) {
    let elapsed = phase_start.elapsed().as_nanos() as u64;
    bench_add_ns(phase, elapsed);
}

pub fn bench_add_blocks_changed(n: usize) {
    BENCHMARK.with(|cell| {
        let mut b = cell.borrow_mut();
        if b.open {
            b.blocks_changed += n;
        }
    });
}

pub fn bench_add_chunks(n: usize) {
    BENCHMARK.with(|cell| {
        let mut b = cell.borrow_mut();
        if b.open {
            b.chunks += n;
        }
    });
}

pub fn bench_add_mobs(n: usize) {
    BENCHMARK.with(|cell| {
        let mut b = cell.borrow_mut();
        if b.open {
            b.mobs += n;
        }
    });
}

pub fn bench_add_players(n: usize) {
    BENCHMARK.with(|cell| {
        let mut b = cell.borrow_mut();
        if b.open {
            b.players += n;
        }
    });
}

pub fn bench_close_silent() -> u64 {
    BENCHMARK.with(|cell| {
        let mut b = cell.borrow_mut();
        if !b.open {
            return 0;
        }
        b.open = false;
        b.start_time.map_or(0, |t| t.elapsed().as_nanos() as u64)
    })
}

pub fn format_rollback_bench_tree(b: &RollbackBenchmark, label: &str) -> String {
    let pct = |ns: u64| -> f64 {
        if b.total_ns > 0 {
            (ns as f64 / b.total_ns as f64) * 100.0
        } else {
            0.0
        }
    };
    let mode = if b.is_hot_ram { "HOT RAM" } else if b.disk_restored { "COLD DISK" } else { "HYBRID" };
    format!(
        "[RReturn][Benchmark] === {label} [{mode}]: {} ({:.3} ms) ===\n\
         |-- Hydrate:          {:>11} ({:5.1}%)\n\
         |-- Flush / DiskFile: {:>11} ({:5.1}%)  [flush {}, files {}, mca {}]\n\
         |-- Streaming:        {:>11} ({:5.1}%)\n\
         |-- Globals & Bosses: {:>11} ({:5.1}%)  [globals {}, bosses {}]\n\
         |-- Chunks & Blocks:  {:>11} ({:5.1}%)  [total {}, changed {}, sec {}]\n\
         |-- BlockEntities:    {:>11} ({:5.1}%)\n\
         |-- BlockTicks:       {:>11} ({:5.1}%)\n\
         |-- Entities ({}):    {:>11} ({:5.1}%)\n\
         |-- Sculk Reset:      {:>11} ({:5.1}%)\n\
         |-- Player & Net:     {:>11} ({:5.1}%)\n\
         |-- ClientSnap:       {:>11} ({:5.1}%)\n\
         +-- Other / Overhead: {:>11} ({:5.1}%)",
        format_ns(b.total_ns),
        b.total_ms,
        format_ns(b.hydrate_ns),
        pct(b.hydrate_ns),
        format_ns(b.flush_save_ns + b.disk_files_ns + b.future_mca_ns),
        pct(b.flush_save_ns + b.disk_files_ns + b.future_mca_ns),
        format_ns(b.flush_save_ns),
        format_ns(b.disk_files_ns),
        format_ns(b.future_mca_ns),
        format_ns(b.streaming_ns),
        pct(b.streaming_ns),
        format_ns(b.globals_ns + b.bosses_ns),
        pct(b.globals_ns + b.bosses_ns),
        format_ns(b.globals_ns),
        format_ns(b.bosses_ns),
        format_ns(b.blocks_ns),
        pct(b.blocks_ns),
        b.chunks_total,
        b.chunks_changed,
        b.sections_changed,
        format_ns(b.containers_ns),
        pct(b.containers_ns),
        format_ns(b.ticks_ns),
        pct(b.ticks_ns),
        b.mobs,
        format_ns(b.entities_ns),
        pct(b.entities_ns),
        format_ns(b.sculk_ns),
        pct(b.sculk_ns),
        format_ns(b.player_ns),
        pct(b.player_ns),
        format_ns(b.client_snap_ns),
        pct(b.client_snap_ns),
        format_ns(b.other_ns),
        pct(b.other_ns),
    )
}

pub fn format_save_bench_tree(b: &SaveBenchmark, label: &str) -> String {
    let pct = |ns: u64| -> f64 {
        if b.total_ns > 0 {
            (ns as f64 / b.total_ns as f64) * 100.0
        } else {
            0.0
        }
    };
    format!(
        "[RReturn][Benchmark] === {label}: {} ({:.3} ms) ===\n\
         |-- Carts Flush:      {:>11} ({:5.1}%)\n\
         |-- Players Snap:     {:>11} ({:5.1}%)\n\
         |-- Chunks & World:   {:>11} ({:5.1}%)  [chunks {}, cow_reused={}]\n\
         |-- Globals:          {:>11} ({:5.1}%)\n\
         |-- ClientSnap:       {:>11} ({:5.1}%)\n\
         |-- QueuePersist:     {:>11} ({:5.1}%)  [entity_cow_reused={}]\n\
         +-- BgDisk Last Write:{:>11}",
        format_ns(b.total_ns),
        b.total_ms,
        format_ns(b.cart_flush_ns),
        pct(b.cart_flush_ns),
        format_ns(b.players_ns),
        pct(b.players_ns),
        format_ns(b.chunks_ns),
        pct(b.chunks_ns),
        b.chunks,
        b.cow_chunks_reused,
        format_ns(b.globals_ns),
        pct(b.globals_ns),
        format_ns(b.client_snap_ns),
        pct(b.client_snap_ns),
        format_ns(b.queue_persist_ns),
        pct(b.queue_persist_ns),
        b.cow_entity_lists_reused,
        format_ns(b.bg_disk_last_ns),
    )
}

pub fn bench_end_and_log() -> String {
    BENCHMARK.with(|cell| {
        let mut b = cell.borrow_mut();
        if !b.open {
            return b.last_report.clone();
        }
        b.open = false;

        let total_nanos = b.start_time.map_or(0, |t| t.elapsed().as_nanos() as u64);
        let is_rollback = b.is_rollback || b.title.starts_with("ROLLBACK");
        let label = if b.title.is_empty() {
            if is_rollback {
                "ROLLBACK RESTORE"
            } else {
                "CHECKPOINT CAPTURE"
            }
        } else {
            b.title.as_str()
        };

        let nanos = b.nanos;
        let get_ns = |p: Phase| nanos[p as usize];
        let sum_ns = |phases: &[Phase]| -> u64 {
            phases.iter().map(|&p| nanos[p as usize]).sum()
        };

        let mut out = String::with_capacity(1024);
        out.push_str(&format!(
            "[RReturn][Benchmark] === {}: {} ({:.3} ms) ===",
            label,
            format_ns(total_nanos),
            total_nanos as f64 / 1_000_000.0
        ));

        if is_rollback {
            let disk_init = sum_ns(&[
                Phase::FlushSave,
                Phase::HydrateSnapshot,
                Phase::RestoreDiskFiles,
                Phase::SaveDirStreaming,
            ]);
            if disk_init > 0 {
                out.push_str(&format!("\n|-- Disk & Snapshot Init: {}", format_ns(disk_init)));
                for (p, name) in [
                    (Phase::FlushSave, "Flush & Save Live"),
                    (Phase::HydrateSnapshot, "Hydrate Snapshot"),
                    (Phase::RestoreDiskFiles, "Restore Disk Files"),
                    (Phase::SaveDirStreaming, "SaveDir & Streaming"),
                ] {
                    let v = get_ns(p);
                    if v > 0 {
                        out.push_str(&format!("\n|   |-- {name}: {}", format_ns(v)));
                    }
                }
            }
            let players_work = get_ns(Phase::PlayersOnline);
            if players_work > 0 || b.players > 0 {
                out.push_str(&format!(
                    "\n|-- Players ({}): {}",
                    b.players,
                    format_ns(players_work)
                ));
            }
            let world = sum_ns(&[Phase::ServerGlobals, Phase::Bosses, Phase::FutureMca]);
            if world > 0 {
                out.push_str(&format!("\n|-- World & Globals: {}", format_ns(world)));
                for (p, name) in [
                    (Phase::ServerGlobals, "ServerGlobals"),
                    (Phase::Bosses, "Bosses & Trader"),
                    (Phase::FutureMca, "Clean Future MCA"),
                ] {
                    let v = get_ns(p);
                    if v > 0 {
                        out.push_str(&format!("\n|   |-- {name}: {}", format_ns(v)));
                    }
                }
            }
            let chunk_sum = sum_ns(&[Phase::ChunkBlocks, Phase::ChunkBeLoad, Phase::BlockTicks]);
            if chunk_sum > 0 || b.chunks > 0 {
                out.push_str(&format!(
                    "\n|-- Chunks ({}, changed blocks {}): {}",
                    b.chunks,
                    b.blocks_changed,
                    format_ns(chunk_sum)
                ));
                out.push_str(&format!("\n|   |-- Blocks: {}", format_ns(get_ns(Phase::ChunkBlocks))));
                out.push_str(&format!("\n|   |-- Block Entities: {}", format_ns(get_ns(Phase::ChunkBeLoad))));
                out.push_str(&format!("\n|   |-- Block Ticks: {}", format_ns(get_ns(Phase::BlockTicks))));
            }
            out.push_str(&format!(
                "\n|-- Entities ({}): {}",
                b.mobs,
                format_ns(get_ns(Phase::SpawnNbt))
            ));
            out.push_str(&format!(
                "\n|-- Sculk Reset: {}",
                format_ns(get_ns(Phase::SculkReset))
            ));
            out.push_str(&format!(
                "\n|-- Client Snap Update: {}",
                format_ns(get_ns(Phase::ClientSnapUpdate))
            ));
        } else {
            out.push_str(&format!("\n|-- Players: {}", format_ns(get_ns(Phase::CapturePlayers))));
            out.push_str(&format!(
                "\n|-- Chunks ({}, mobs {}): {}",
                b.chunks,
                b.mobs,
                format_ns(get_ns(Phase::CaptureChunks))
            ));
            out.push_str(&format!("\n|-- Globals: {}", format_ns(get_ns(Phase::CaptureGlobals))));
            out.push_str(&format!(
                "\n|-- Client Snap: {}",
                format_ns(get_ns(Phase::CaptureWorldState))
            ));
            out.push_str(&format!(
                "\n|-- Queue Persist: {}",
                format_ns(get_ns(Phase::QueueDiskPersist))
            ));
        }

        b.last_report = out.clone();
        out
    })
}

enum BenchLogMsg {
    Text { world_root: PathBuf, text: String },
    Rollback {
        world_root: PathBuf,
        slot: String,
        bench: RollbackBenchmark,
        emit_log: bool,
    },
    Save {
        world_root: PathBuf,
        slot: String,
        bench: SaveBenchmark,
        emit_log: bool,
    },
    ClientRollback {
        world_root: PathBuf,
        slot: String,
        bench: ClientRollbackBenchmark,
        emit_log: bool,
    },
}

static BENCH_LOG_TX: OnceLock<mpsc::SyncSender<BenchLogMsg>> = OnceLock::new();

fn write_log_line(world_root: &Path, text: &str) {
    if let Some(instance_dir) = world_root.parent().and_then(|p| p.parent()) {
        let logs_dir = instance_dir.join("logs").join("rreturn");
        let _ = std::fs::create_dir_all(&logs_dir);
        let log_file = logs_dir.join("rreturn.log");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_file)
        {
            use std::io::Write;
            let _ = writeln!(f, "{text}");
        }
    }

    let world_logs_dir = world_root.join("logs").join("rreturn");
    let _ = std::fs::create_dir_all(&world_logs_dir);
    let world_log = world_logs_dir.join("benchmark.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(world_log)
    {
        use std::io::Write;
        let _ = writeln!(f, "{text}");
    }
}

fn ensure_bench_log_tx() -> &'static mpsc::SyncSender<BenchLogMsg> {
    BENCH_LOG_TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<BenchLogMsg>(256);
        let _ = std::thread::Builder::new()
            .name("rreturn-bench-log".to_owned())
            .spawn(move || {
                while let Ok(msg) = rx.recv() {
                    match msg {
                        BenchLogMsg::Text { world_root, text } => {
                            write_log_line(&world_root, &text);
                        }
                        BenchLogMsg::Rollback {
                            world_root,
                            slot,
                            bench,
                            emit_log,
                        } => {
                            let label = format!("ROLLBACK RESTORE [{slot}]");
                            let text = format_rollback_bench_tree(&bench, &label);
                            if emit_log {
                                log::info!("{text}");
                            }
                            write_log_line(&world_root, &text);
                        }
                        BenchLogMsg::Save {
                            world_root,
                            slot,
                            bench,
                            emit_log,
                        } => {
                            let label = format!("CHECKPOINT CAPTURE [{slot}]");
                            let text = format_save_bench_tree(&bench, &label);
                            if emit_log {
                                log::info!("{text}");
                            }
                            write_log_line(&world_root, &text);
                        }
                        BenchLogMsg::ClientRollback {
                            world_root,
                            slot,
                            bench,
                            emit_log,
                        } => {
                            let text = format!(
                                "[RReturn][Client-Spark] === CLIENT ROLLBACK [{}]: {} ({:.3} ms) ===\n\
                                 |-- Reset/Clear: {} | SnapLookup: {} | Scan/Swap: {} | PollRemote: {} | UI: {}\n\
                                 |-- Chunks: {} total | {} swapped | {} dirty sections | delta_cursor={}",
                                slot,
                                format_ns(bench.total_ns),
                                bench.total_ms,
                                format_ns(bench.reset_ns),
                                format_ns(bench.lookup_ns),
                                format_ns(bench.scan_swap_ns),
                                format_ns(bench.poll_remote_ns),
                                format_ns(bench.ui_ns),
                                bench.chunks_total,
                                bench.chunks_swapped,
                                bench.sections_dirtied,
                                bench.used_delta_cursor
                            );
                            if emit_log {
                                log::info!("{text}");
                            }
                            write_log_line(&world_root, &text);
                        }
                    }
                }
            });
        tx
    })
}

pub fn append_to_rreturn_log(world_root: &Path, text: &str) {
    let _ = ensure_bench_log_tx().try_send(BenchLogMsg::Text {
        world_root: world_root.to_path_buf(),
        text: text.to_owned(),
    });
}

pub fn enqueue_rollback_bench_log(
    world_root: &Path,
    slot: &str,
    bench: RollbackBenchmark,
    emit_log: bool,
) {
    let _ = ensure_bench_log_tx().try_send(BenchLogMsg::Rollback {
        world_root: world_root.to_path_buf(),
        slot: slot.to_owned(),
        bench,
        emit_log,
    });
}

pub fn enqueue_save_bench_log(
    world_root: &Path,
    slot: &str,
    bench: SaveBenchmark,
    emit_log: bool,
) {
    let _ = ensure_bench_log_tx().try_send(BenchLogMsg::Save {
        world_root: world_root.to_path_buf(),
        slot: slot.to_owned(),
        bench,
        emit_log,
    });
}

pub fn enqueue_client_rollback_bench_log(
    world_root: &Path,
    slot: &str,
    bench: ClientRollbackBenchmark,
    emit_log: bool,
) {
    let _ = ensure_bench_log_tx().try_send(BenchLogMsg::ClientRollback {
        world_root: world_root.to_path_buf(),
        slot: slot.to_owned(),
        bench,
        emit_log,
    });
}
