use super::super::{Dim, Game};
use super::disk_schema::*;
use super::disk_schema_entities::DiskUiSnapshot;
use super::persistence::*;
use super::rrbin::*;
use super::rrbin_files::*;
use super::rrtl::*;
use super::scrub_disk_codec::*;
use super::scrub_disk_types::*;
use super::snapshots::*;
use super::storage::*;
use horizon_client::{
    biome::Biomes,
    chunk::{Chunk, LevelShape},
    fast_hash::FxHashMap,
    save::{dimension_dir, write_dat, SaveDir, SaveTables},
};
use horizon_world::{compression::Compression, nbt::Tag, registry::BlockRegistry};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc, Arc, Condvar, Mutex, OnceLock,
    },
    time::Instant,
};

const RRCH_MAGIC: [u8; 4] = *b"RRCH";
const RRCH_VERSION: u16 = 2;
const RRCH_HEADER_LEN: usize = 20;
const RRCH_MAX_RAW: usize = 512 * 1024 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct DiskFastDimChunks {
    pub dim: String,
    pub chunks: Vec<((i32, i32), DiskPooledChunk)>,
    pub block_names: Vec<((i32, i32, i32), Vec<u8>)>,
    pub be_attachments: Vec<((i32, i32, i32), Vec<u8>)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct DiskFastChunksFile {
    pub section_pool: Vec<DiskSectionData>,
    pub dims: Vec<DiskFastDimChunks>,
}

static CHUNK_UNLOAD_EPOCH: AtomicU64 = AtomicU64::new(1);
static WORLD_DISK_MUTATION_EPOCH: AtomicU64 = AtomicU64::new(1);
static BG_DISK_PERSIST_LAST_NS: AtomicU64 = AtomicU64::new(0);
static BG_DISK_PERSIST_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static BG_DISK_COPY_LOCK: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();
static COMMIT_DISK_REGION_FILES: OnceLock<Mutex<HashMap<String, HashSet<PathBuf>>>> = OnceLock::new();
static IN_FLIGHT_PERSIST_COMMITS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
static IN_FLIGHT_UI_PATHS: OnceLock<Mutex<HashMap<PathBuf, usize>>> = OnceLock::new();
static PREWARMED_FAST_CHUNKS: OnceLock<Mutex<VecDeque<(PathBuf, DiskFastChunksFile)>>> =
    OnceLock::new();
static PREWARM_FAST_TX: OnceLock<mpsc::Sender<PathBuf>> = OnceLock::new();

pub fn bump_chunk_unload_epoch() {
    CHUNK_UNLOAD_EPOCH.fetch_add(1, Ordering::Release);
}

pub fn current_chunk_unload_epoch() -> u64 {
    CHUNK_UNLOAD_EPOCH.load(Ordering::Acquire)
}

pub fn bump_world_disk_mutation_epoch() {
    WORLD_DISK_MUTATION_EPOCH.fetch_add(1, Ordering::Release);
}

pub fn current_world_disk_mutation_epoch() -> u64 {
    WORLD_DISK_MUTATION_EPOCH.load(Ordering::Acquire)
}

pub fn bg_disk_persist_last_ns() -> u64 {
    BG_DISK_PERSIST_LAST_NS.load(Ordering::Relaxed)
}

pub fn bg_disk_persist_in_flight() -> usize {
    BG_DISK_PERSIST_IN_FLIGHT.load(Ordering::Acquire)
}

fn bg_copy_pair() -> &'static (Mutex<bool>, Condvar) {
    BG_DISK_COPY_LOCK.get_or_init(|| (Mutex::new(false), Condvar::new()))
}

pub fn set_bg_disk_copying_world(copying: bool) {
    let (mu, cv) = bg_copy_pair();
    if let Ok(mut guard) = mu.lock() {
        *guard = copying;
        if !copying {
            cv.notify_all();
        }
    }
}

pub fn wait_if_bg_disk_copying_world() {
    let (mu, cv) = bg_copy_pair();
    if let Ok(mut guard) = mu.lock() {
        while *guard {
            guard = match cv.wait(guard) {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }
}

struct BgWorldCopyGuard;

impl Drop for BgWorldCopyGuard {
    fn drop(&mut self) {
        set_bg_disk_copying_world(false);
    }
}

fn commit_region_map() -> &'static Mutex<HashMap<String, HashSet<PathBuf>>> {
    COMMIT_DISK_REGION_FILES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn get_commit_disk_region_files(commit_id: &str) -> Option<HashSet<PathBuf>> {
    commit_region_map()
        .lock()
        .ok()
        .and_then(|m| m.get(commit_id).cloned())
}

pub fn get_slot_disk_region_files(key: &str) -> Option<HashSet<PathBuf>> {
    get_commit_disk_region_files(key)
}

pub fn set_commit_disk_region_files(commit_id: &str, files: HashSet<PathBuf>) {
    if let Ok(mut m) = commit_region_map().lock() {
        m.insert(commit_id.to_owned(), files);
    }
}

pub fn clear_commit_disk_region_files(commit_id: &str) {
    if let Ok(mut m) = commit_region_map().lock() {
        m.remove(commit_id);
    }
}

pub fn clear_slot_disk_region_files(key: &str) {
    clear_commit_disk_region_files(key);
}

fn clear_all_commit_disk_region_files() {
    if let Ok(mut m) = commit_region_map().lock() {
        m.clear();
    }
}

fn encode_fast_chunks_payload(
    chunks_by_dim: &[(Dim, Arc<FxHashMap<(i32, i32), Arc<Chunk>>>)],
    fast_meta_by_dim: &[(
        Dim,
        Vec<((i32, i32, i32), Vec<u8>)>,
        Vec<((i32, i32, i32), Vec<u8>)>,
    )],
) -> Option<Vec<u8>> {
    let mut sec_pool = DiskSectionPoolEncoder::default();
    let mut dims = Vec::with_capacity(chunks_by_dim.len());
    for (dim, chunks) in chunks_by_dim {
        let mut entries = Vec::with_capacity(chunks.len());
        for (&pos, chunk) in chunks.iter() {
            entries.push((pos, pooled_chunk_to_disk(chunk, &mut sec_pool)));
        }
        let (block_names, be_attachments) = fast_meta_by_dim
            .iter()
            .find(|(d, _, _)| d == dim)
            .map(|(_, bn, atts)| (bn.clone(), atts.clone()))
            .unwrap_or_default();
        dims.push(DiskFastDimChunks {
            dim: dim.id().to_owned(),
            chunks: entries,
            block_names,
            be_attachments,
        });
    }
    let file = DiskFastChunksFile {
        section_pool: sec_pool.pool,
        dims,
    };
    let raw = rrbin_encode(&file).ok()?;
    let (codec, stored) = match Compression::Lz4.encode(&raw) {
        Ok(enc) if enc.len() < raw.len() => (0u16, enc),
        _ => (1u16, raw.clone()),
    };
    let raw_len = u32::try_from(raw.len()).ok()?;
    let stored_len = u32::try_from(stored.len()).ok()?;
    let crc = rrtl_crc32(&stored);
    let mut out = Vec::with_capacity(RRCH_HEADER_LEN + stored.len());
    out.extend_from_slice(&RRCH_MAGIC);
    out.extend_from_slice(&RRCH_VERSION.to_le_bytes());
    out.extend_from_slice(&codec.to_le_bytes());
    out.extend_from_slice(&raw_len.to_le_bytes());
    out.extend_from_slice(&stored_len.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&stored);
    Some(out)
}

pub fn read_fast_chunks_file(cp_dir: &Path) -> Option<DiskFastChunksFile> {
    if let Some(cached) = PREWARMED_FAST_CHUNKS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .ok()
        .and_then(|mut q| {
            q.iter()
                .position(|(p, _)| p == cp_dir)
                .and_then(|i| q.remove(i).map(|(_, f)| f))
        })
    {
        return Some(cached);
    }
    read_fast_chunks_file_from_disk(cp_dir)
}

fn read_fast_chunks_file_from_disk(cp_dir: &Path) -> Option<DiskFastChunksFile> {
    let mut f = fs::File::open(cp_dir.join("chunks_fast.rrch")).ok()?;
    let mut hdr = [0u8; RRCH_HEADER_LEN];
    f.read_exact(&mut hdr).ok()?;
    if hdr[0..4] != RRCH_MAGIC {
        return None;
    }
    let version = u16::from_le_bytes([hdr[4], hdr[5]]);
    if version != RRCH_VERSION {
        return None;
    }
    let codec = u16::from_le_bytes([hdr[6], hdr[7]]);
    let raw_len = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
    let stored_len = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
    let expected_crc = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]);
    if raw_len > RRCH_MAX_RAW || stored_len > RRCH_MAX_RAW {
        return None;
    }
    let mut stored = vec![0u8; stored_len];
    f.read_exact(&mut stored).ok()?;
    if rrtl_crc32(&stored) != expected_crc {
        return None;
    }
    let raw = match codec {
        0 => Compression::Lz4.decode(&stored, raw_len.saturating_add(64)).ok()?,
        1 => stored,
        _ => return None,
    };
    rrbin_decode(&raw).ok()
}

struct PendingDiskPersistCommit {
    commit_id: String,
    world_root: PathBuf,
    snap: Arc<TimelineSnapshot>,
    record: rr_vcs::CommitRecord,
    ui_disk: Option<DiskUiSnapshot>,
    trim_autosave_max: Option<usize>,
}

std::thread_local! {
    static PENDING_DISK_PERSISTS: RefCell<VecDeque<PendingDiskPersistCommit>> =
        const { RefCell::new(VecDeque::new()) };
}

pub struct DiskCommitPersistJob {
    pub world_root: PathBuf,
    pub commit_id: String,
    pub record: rr_vcs::CommitRecord,
    pub ui_disk: Option<DiskUiSnapshot>,
    pub trim_autosave_max: Option<usize>,
    pub core_meta: DiskCoreMeta,
    pub levels_meta: DiskLevelsMeta,
    pub globals_tag: Tag,
    pub chunks_by_dim: Vec<(Dim, Arc<FxHashMap<(i32, i32), Arc<Chunk>>>)>,
    pub fast_meta_by_dim: Vec<(
        Dim,
        Vec<((i32, i32, i32), Vec<u8>)>,
        Vec<((i32, i32, i32), Vec<u8>)>,
    )>,
    pub anvil_chunks_by_dim: Vec<(Dim, LevelShape, Vec<Arc<Chunk>>)>,
    pub entities_by_dim: Vec<(
        Dim,
        LevelShape,
        Vec<((i32, i32), Vec<Tag>)>,
        Vec<(i32, i32)>,
    )>,
    pub registry: &'static BlockRegistry,
    pub biomes: Arc<Biomes>,
    pub save_tables: Option<Arc<SaveTables>>,
}

enum BgDiskJob {
    PersistCommit(Box<DiskCommitPersistJob>),
    GcRepo { world_root: PathBuf },
    FlushBarrier(mpsc::SyncSender<()>),
}

enum UiDiskJob {
    PersistUi {
        path: PathBuf,
        ui: DiskUiSnapshot,
    },
    FlushBarrier(mpsc::SyncSender<()>),
}

static DISK_PERSIST_TX: OnceLock<mpsc::Sender<BgDiskJob>> = OnceLock::new();
static UI_PERSIST_TX: OnceLock<mpsc::Sender<UiDiskJob>> = OnceLock::new();

fn in_flight_commits_lock() -> &'static Mutex<HashMap<String, usize>> {
    IN_FLIGHT_PERSIST_COMMITS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn in_flight_ui_lock() -> &'static Mutex<HashMap<PathBuf, usize>> {
    IN_FLIGHT_UI_PATHS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn bump_in_flight_commit(commit_id: &str, delta: isize) {
    if let Ok(mut map) = in_flight_commits_lock().lock() {
        let cur = map.get(commit_id).copied().unwrap_or(0);
        let next = if delta >= 0 {
            cur.saturating_add(delta as usize)
        } else {
            cur.saturating_sub((-delta) as usize)
        };
        if next == 0 {
            map.remove(commit_id);
        } else {
            map.insert(commit_id.to_owned(), next);
        }
    }
}

fn current_in_flight_commit_ids() -> Vec<String> {
    let mut ids: Vec<String> = in_flight_commits_lock()
        .lock()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    PENDING_DISK_PERSISTS.with(|q| {
        for p in q.borrow().iter() {
            if !ids.contains(&p.commit_id) {
                ids.push(p.commit_id.clone());
            }
        }
    });
    ids
}

pub fn is_commit_persist_in_flight(commit_id: &str) -> bool {
    let clean = commit_id.trim();
    in_flight_commits_lock()
        .lock()
        .is_ok_and(|m| m.get(clean).copied().unwrap_or(0) > 0)
}

pub fn is_slot_persist_in_flight(key: &str) -> bool {
    is_commit_persist_in_flight(key)
}

fn ui_persist_tx() -> &'static mpsc::Sender<UiDiskJob> {
    UI_PERSIST_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<UiDiskJob>();
        let _ = std::thread::Builder::new()
            .name("rreturn-ui-persist".to_owned())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        UiDiskJob::PersistUi { path, ui } => {
                            let _ = write_rrui_file(&path, &ui);
                            if let Ok(mut map) = in_flight_ui_lock().lock() {
                                let cur = map.get(&path).copied().unwrap_or(0);
                                if cur <= 1 {
                                    map.remove(&path);
                                } else {
                                    map.insert(path, cur - 1);
                                }
                            }
                            BG_DISK_PERSIST_IN_FLIGHT.fetch_sub(1, Ordering::Release);
                        }
                        UiDiskJob::FlushBarrier(reply) => {
                            let _ = reply.send(());
                        }
                    }
                }
            });
        tx
    })
}

fn disk_persist_tx() -> &'static mpsc::Sender<BgDiskJob> {
    DISK_PERSIST_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<BgDiskJob>();
        let _ = std::thread::Builder::new()
            .name("rreturn-disk-persist".to_owned())
            .spawn(move || {
                let mut world_stat_caches: HashMap<PathBuf, HashMap<String, (u64, i128, String)>> =
                    HashMap::new();
                while let Ok(job) = rx.recv() {
                    match job {
                        BgDiskJob::PersistCommit(commit_job) => {
                            let cid = commit_job.commit_id.clone();
                            let t0 = Instant::now();
                            let cache = world_stat_caches
                                .entry(commit_job.world_root.clone())
                                .or_default();
                            worker_process_persist_commit(*commit_job, cache);
                            BG_DISK_PERSIST_LAST_NS.store(
                                t0.elapsed().as_nanos().min(u64::MAX as u128) as u64,
                                Ordering::Relaxed,
                            );
                            bump_in_flight_commit(&cid, -1);
                            BG_DISK_PERSIST_IN_FLIGHT.fetch_sub(1, Ordering::Release);
                        }
                        BgDiskJob::GcRepo { world_root } => {
                            let protected = in_flight_commits_lock()
                                .lock()
                                .map(|m| m.keys().cloned().collect::<Vec<_>>())
                                .unwrap_or_default();
                            let _ = rr_vcs::gc_unreachable_objects(&world_root, &protected);
                            BG_DISK_PERSIST_IN_FLIGHT.fetch_sub(1, Ordering::Release);
                        }
                        BgDiskJob::FlushBarrier(reply) => {
                            let _ = reply.send(());
                        }
                    }
                }
            });
        tx
    })
}

fn is_region_rel_path(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    parts.len() == 5
        && parts[0] == "dimensions"
        && matches!(parts[3], "region" | "entities" | "poi")
}

fn seed_stage_region_file(
    world_root: &Path,
    stage_dir: &Path,
    dim_root: &Path,
    folder: &str,
    rx: i32,
    rz: i32,
    blobs: &BTreeMap<String, String>,
) -> bool {
    let Ok(dim_rel) = dim_root.strip_prefix(stage_dir) else {
        return false;
    };
    let rel = format!(
        "{}/{}/r.{}.{}.mca",
        dim_rel.to_string_lossy().replace('\\', "/"),
        folder,
        rx,
        rz
    );
    let Some(sha) = blobs.get(&rel) else {
        return false;
    };
    let dst = dim_root.join(folder).join(format!("r.{}.{}.mca", rx, rz));
    if dst.exists() {
        return true;
    }
    if let Some(parent) = dst.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::copy(rr_vcs::object_path(world_root, sha), dst).is_ok()
}

fn worker_process_persist_commit(
    mut job: DiskCommitPersistJob,
    stat_cache: &mut HashMap<String, (u64, i128, String)>,
) {
    let cid = job.commit_id.clone();
    if cid.is_empty() {
        return;
    }
    let tree_dir = rr_vcs::commit_tree_dir(&job.world_root, &cid);
    invalidate_prewarmed_fast_chunks(&tree_dir);

    let stage_dir = rr_vcs::commit_dir(&job.world_root, &cid).join(".stage");
    if stage_dir.exists() && fs::remove_dir_all(&stage_dir).is_err() {
        return;
    }

    let write_res = (|| -> std::io::Result<BTreeMap<String, String>> {
        fs::create_dir_all(&stage_dir)?;

        let mut blobs = {
            set_bg_disk_copying_world(true);
            let _guard = BgWorldCopyGuard;
            ingest_live_world_files_to_blobs(&job.world_root, stat_cache)?
        };

        for (dim, _) in &job.chunks_by_dim {
            let dim_root = dimension_dir(&stage_dir, dim.id());
            let _ = fs::create_dir_all(&dim_root);
        }

        for (dim, shape, mut ents, resident_keys) in job.entities_by_dim {
            if ents.is_empty() && resident_keys.is_empty() {
                continue;
            }
            let dim_root = dimension_dir(&stage_dir, dim.id());
            let _ = fs::create_dir_all(&dim_root);
            let mut regions: HashSet<(i32, i32)> = HashSet::new();
            for &((cx, cz), _) in &ents {
                regions.insert((cx.div_euclid(32), cz.div_euclid(32)));
            }
            for &(cx, cz) in &resident_keys {
                regions.insert((cx.div_euclid(32), cz.div_euclid(32)));
            }
            let mut seeded_regions: HashSet<(i32, i32)> = HashSet::new();
            for (rx, rz) in regions {
                if seed_stage_region_file(
                    &job.world_root,
                    &stage_dir,
                    &dim_root,
                    "entities",
                    rx,
                    rz,
                    &blobs,
                ) {
                    seeded_regions.insert((rx, rz));
                }
            }
            if !ents.is_empty() || !seeded_regions.is_empty() {
                let sd = SaveDir::new(dim_root, shape);
                if !seeded_regions.is_empty() {
                    let mut present_keys: HashSet<(i32, i32)> =
                        HashSet::with_capacity(ents.len());
                    for &((cx, cz), ref list) in &ents {
                        present_keys.insert((cx, cz));
                        if list.is_empty()
                            && seeded_regions.contains(&(cx.div_euclid(32), cz.div_euclid(32)))
                        {
                            let _ = sd.load_entities(cx, cz);
                        }
                    }
                    for (cx, cz) in resident_keys {
                        if !present_keys.contains(&(cx, cz))
                            && seeded_regions.contains(&(cx.div_euclid(32), cz.div_euclid(32)))
                        {
                            let _ = sd.load_entities(cx, cz);
                            ents.push(((cx, cz), Vec::new()));
                        }
                    }
                }
                if !ents.is_empty() {
                    let _ = sd.save_entities(ents);
                }
            }
        }

        for (dim, shape, chunks) in job.anvil_chunks_by_dim {
            if chunks.is_empty() {
                continue;
            }
            let dim_root = dimension_dir(&stage_dir, dim.id());
            let _ = fs::create_dir_all(&dim_root);
            let mut regions: HashSet<(i32, i32)> = HashSet::new();
            for c in &chunks {
                regions.insert((c.x.div_euclid(32), c.z.div_euclid(32)));
            }
            for (rx, rz) in regions {
                seed_stage_region_file(
                    &job.world_root,
                    &stage_dir,
                    &dim_root,
                    "region",
                    rx,
                    rz,
                    &blobs,
                );
                seed_stage_region_file(
                    &job.world_root,
                    &stage_dir,
                    &dim_root,
                    "poi",
                    rx,
                    rz,
                    &blobs,
                );
            }
            let sd = SaveDir::new(dim_root, shape);
            if let Some(tables) = &job.save_tables {
                let _ = sd.tables.set(Arc::clone(tables));
            }
            let _ = sd.save(&chunks, job.registry, &job.biomes);
        }

        let mut no_cache = HashMap::new();
        ingest_world_dir_recursive(
            &job.world_root,
            &stage_dir.join("dimensions"),
            "dimensions",
            &mut no_cache,
            &mut blobs,
        )?;

        if let Some(fast_bytes) =
            encode_fast_chunks_payload(&job.chunks_by_dim, &job.fast_meta_by_dim)
        {
            let sha = rr_vcs::store_object_bytes(&job.world_root, &fast_bytes)?;
            blobs.insert("chunks_fast.rrch".to_owned(), sha);
        }

        let mut region_set = HashSet::new();
        let mut rel_regions = Vec::new();
        for rel in blobs.keys() {
            if is_region_rel_path(rel) {
                region_set.insert(job.world_root.join(rel));
                rel_regions.push(rel.clone());
            }
        }
        rel_regions.sort_unstable();
        job.core_meta.region_files = rel_regions;

        let globals_path = stage_dir.join("rreturn_globals.dat");
        write_dat(&globals_path, job.globals_tag)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let globals_bytes = fs::read(&globals_path)?;
        blobs.insert(
            "rreturn_globals.dat".to_owned(),
            rr_vcs::store_object_bytes(&job.world_root, &globals_bytes)?,
        );

        let rrsn_path = stage_dir.join("checkpoint.rrsn");
        write_rrsn_file(
            &rrsn_path,
            job.record.game_time,
            job.record.saved_at_unix,
            job.core_meta.guests.len() as u32,
            &job.core_meta,
            &job.levels_meta,
        )?;
        let rrsn_bytes = fs::read(&rrsn_path)?;
        blobs.insert(
            "checkpoint.rrsn".to_owned(),
            rr_vcs::store_object_bytes(&job.world_root, &rrsn_bytes)?,
        );

        if let Some(ref ui_disk) = job.ui_disk {
            let ui_path = stage_dir.join("ui.rrsn");
            write_rrui_file(&ui_path, ui_disk)?;
            let ui_bytes = fs::read(&ui_path)?;
            blobs.insert(
                "ui.rrsn".to_owned(),
                rr_vcs::store_object_bytes(&job.world_root, &ui_bytes)?,
            );
        }

        set_commit_disk_region_files(&cid, region_set);
        Ok(blobs)
    })();

    let _ = fs::remove_dir_all(&stage_dir);
    let Ok(blobs) = write_res else {
        return;
    };
    job.record.blobs = blobs;
    let _ = rr_vcs::finalize_commit_record(&job.world_root, job.record, true);
    invalidate_prewarmed_fast_chunks(&tree_dir);

    if let Some(max_commits) = job.trim_autosave_max
        && max_commits > 0
        && rr_vcs::trim_branch_history(&job.world_root, rr_vcs::AUTOSAVE_BRANCH, max_commits) > 0
    {
        let protected = current_in_flight_commit_ids();
        let _ = rr_vcs::gc_unreachable_objects(&job.world_root, &protected);
    }
}

pub fn enqueue_pending_disk_persist_commit(
    world_root: &Path,
    record: rr_vcs::CommitRecord,
    snap: Arc<TimelineSnapshot>,
    ui_disk: Option<DiskUiSnapshot>,
    trim_autosave_max: Option<usize>,
) {
    let cid = record.id.clone();
    if cid.is_empty() {
        return;
    }
    invalidate_prewarmed_fast_chunks(&commit_cp_dir(world_root, &cid));
    let wr = world_root.to_path_buf();
    PENDING_DISK_PERSISTS.with(|q| {
        let mut q = q.borrow_mut();
        q.retain(|p| p.commit_id != cid);
        q.push_back(PendingDiskPersistCommit {
            commit_id: cid,
            world_root: wr,
            snap,
            record,
            ui_disk,
            trim_autosave_max,
        });
    });
}

pub fn enqueue_bg_vcs_gc(world_root: &Path) {
    BG_DISK_PERSIST_IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
    if disk_persist_tx()
        .send(BgDiskJob::GcRepo {
            world_root: world_root.to_path_buf(),
        })
        .is_err()
    {
        BG_DISK_PERSIST_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

fn level_has_any_entities(l: &LevelSnapshot) -> bool {
    !l.mobs.is_empty()
        || !l.dropped.is_empty()
        || !l.orbs.is_empty()
        || !l.projectiles.is_empty()
        || !l.boats.is_empty()
        || !l.carts.is_empty()
        || !l.tnts.is_empty()
        || !l.falling.is_empty()
        || !l.paintings.is_empty()
        || !l.item_frames.is_empty()
        || !l.armor_stands.is_empty()
        || !l.cushions.is_empty()
        || !l.others.is_empty()
        || !l.crystals.is_empty()
        || !l.fangs.is_empty()
        || l.dragon.is_some()
        || !l.tridents.is_empty()
        || !l.rockets.is_empty()
        || !l.breath_clouds.is_empty()
        || !l.ominous_spawners.is_empty()
}

fn dispatch_one_pending_disk_persist(game: &mut Game<'_>, item: PendingDiskPersistCommit) {
    if game.remote.is_some() {
        return;
    }
    let snap = &item.snap;
    let same_tick_and_world =
        game.world.game_time == snap.game_time && game.world_root == item.world_root;

    if same_tick_and_world {
        game.save_world_state();
        game.score.storage.save(&game.world_root);
        game.score.stopwatches.save(&game.world_root);
        game.save_scoreboard();
        game.save_bossbars();
        game.save_schedule();
        game.save_maps();
        game.save_portal_arrivals(true);
        game.raiding.raids.dirty = true;
        game.save_raids();
        game.save_fight();
        game.save_wandering_trader();
        let _ = game.save_game_metadata(true);
    }

    let orig_dim = game.dim;
    let mut chunks_by_dim = Vec::with_capacity(snap.levels.len());
    let mut fast_meta_by_dim = Vec::with_capacity(snap.levels.len());
    let mut anvil_chunks_by_dim = Vec::with_capacity(snap.levels.len());
    let mut entities_by_dim = Vec::with_capacity(snap.levels.len());

    let dims: Vec<Dim> = snap.levels.keys().copied().collect();
    for dim in dims {
        let Some(lsnap) = snap.levels.get(&dim) else {
            continue;
        };
        chunks_by_dim.push((dim, Arc::clone(&lsnap.chunks)));

        let mut encoded_names = Vec::with_capacity(lsnap.block_names.len());
        for (&pos, tag) in lsnap.block_names.iter() {
            if let Some(bytes) = rrtl_encode_tag_bytes(tag) {
                encoded_names.push((pos, bytes));
            }
        }
        let mut encoded_atts = Vec::with_capacity(lsnap.be_attachments.len());
        for (pos, att) in &lsnap.be_attachments {
            if let Some(bytes) = rrtl_encode_tag_bytes(&Tag::Compound(att.to_nbt())) {
                encoded_atts.push((*pos, bytes));
            }
        }
        fast_meta_by_dim.push((dim, encoded_names, encoded_atts));

        if same_tick_and_world {
            if dim == orig_dim {
                let keys: HashSet<(i32, i32)> = lsnap.chunks.keys().copied().collect();
                let resident_keys: Vec<(i32, i32)> = keys.iter().copied().collect();
                let ents = game.rreturn_entity_chunks_for_keys(&keys);
                let dirty_chunks = game.with_entities(
                    game.world
                        .modified
                        .iter()
                        .filter_map(|k| lsnap.chunks.get(k)),
                );
                anvil_chunks_by_dim.push((dim, game.save.shape, dirty_chunks));
                entities_by_dim.push((dim, game.save.shape, ents, resident_keys));
            } else if game.levels.parked.contains_key(&dim)
                && (level_has_any_entities(lsnap)
                    || game
                        .levels
                        .parked
                        .get(&dim)
                        .is_some_and(|p| !p.world.modified.is_empty()))
                && game.enter_level(dim).is_ok()
            {
                let keys: HashSet<(i32, i32)> = lsnap.chunks.keys().copied().collect();
                let resident_keys: Vec<(i32, i32)> = keys.iter().copied().collect();
                let ents = game.rreturn_entity_chunks_for_keys(&keys);
                let dirty_chunks = game.with_entities(
                    game.world
                        .modified
                        .iter()
                        .filter_map(|k| lsnap.chunks.get(k)),
                );
                anvil_chunks_by_dim.push((dim, game.save.shape, dirty_chunks));
                entities_by_dim.push((dim, game.save.shape, ents, resident_keys));
                let _ = game.enter_level(orig_dim);
            }
        } else if dim == orig_dim {
            let chunks: Vec<Arc<Chunk>> = lsnap.chunks.values().cloned().collect();
            anvil_chunks_by_dim.push((dim, game.save.shape, chunks));
        }
    }

    let core_meta =
        build_disk_core_meta(&item.world_root, &item.commit_id, item.record.saved_at_unix, snap);
    let levels_meta = build_disk_levels_meta(snap);
    let globals_tag = build_rreturn_globals_tag(snap, Some(game.res.facts()));

    let job = DiskCommitPersistJob {
        world_root: item.world_root,
        commit_id: item.commit_id.clone(),
        record: item.record,
        ui_disk: item.ui_disk,
        trim_autosave_max: item.trim_autosave_max,
        core_meta,
        levels_meta,
        globals_tag,
        chunks_by_dim,
        fast_meta_by_dim,
        anvil_chunks_by_dim,
        entities_by_dim,
        registry: game.pack.assets.registry,
        biomes: Arc::clone(game.res.biomes()),
        save_tables: game.save.tables.get().cloned(),
    };

    bump_in_flight_commit(&item.commit_id, 1);
    BG_DISK_PERSIST_IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
    if disk_persist_tx()
        .send(BgDiskJob::PersistCommit(Box::new(job)))
        .is_err()
    {
        bump_in_flight_commit(&item.commit_id, -1);
        BG_DISK_PERSIST_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn dispatch_pending_disk_persists(game: &mut Game<'_>) {
    let next = PENDING_DISK_PERSISTS.with(|q| q.borrow_mut().pop_front());
    if let Some(item) = next {
        dispatch_one_pending_disk_persist(game, item);
    }
}

pub fn dispatch_all_pending_disk_persists(game: &mut Game<'_>) {
    loop {
        let next = PENDING_DISK_PERSISTS.with(|q| q.borrow_mut().pop_front());
        match next {
            Some(item) => dispatch_one_pending_disk_persist(game, item),
            None => break,
        }
    }
}

pub fn prepare_disk_for_commit_rollback(game: &mut Game<'_>, commit_id: &str, need_disk: bool) {
    dispatch_all_pending_disk_persists(game);
    if !need_disk {
        return;
    }
    wait_if_bg_disk_copying_world();
    if is_commit_persist_in_flight(commit_id) {
        flush_background_disk_worker_only();
    }
}

pub fn prepare_disk_for_slot_rollback(game: &mut Game<'_>, key: &str, need_disk: bool) {
    prepare_disk_for_commit_rollback(game, key, need_disk);
}

pub fn discard_or_wait_commit_disk_persist(commit_id: &str) {
    let clean = commit_id.trim();
    PENDING_DISK_PERSISTS.with(|q| q.borrow_mut().retain(|p| p.commit_id != clean));
    if is_commit_persist_in_flight(clean) {
        flush_background_disk_worker_only();
    }
}

pub fn discard_or_wait_slot_disk_persist(key: &str) {
    discard_or_wait_commit_disk_persist(key);
}

pub fn flush_and_wait_disk_persists(game: &mut Game<'_>) {
    dispatch_all_pending_disk_persists(game);
    flush_background_disk_worker_only();
}

pub fn flush_background_disk_worker_only() {
    let (tx, rx) = mpsc::sync_channel(1);
    if disk_persist_tx().send(BgDiskJob::FlushBarrier(tx)).is_ok() {
        let _ = rx.recv();
    }
    if let Some(ui_tx) = UI_PERSIST_TX.get() {
        let (utx, urx) = mpsc::sync_channel(1);
        if ui_tx.send(UiDiskJob::FlushBarrier(utx)).is_ok() {
            let _ = urx.recv();
        }
    }
}

pub fn flush_ui_disk_persist_for_path(path: &Path) {
    let pending = in_flight_ui_lock()
        .lock()
        .is_ok_and(|m| m.get(path).copied().unwrap_or(0) > 0);
    if !pending {
        return;
    }
    let (tx, rx) = mpsc::sync_channel(1);
    if ui_persist_tx().send(UiDiskJob::FlushBarrier(tx)).is_ok() {
        let _ = rx.recv();
    }
}

pub fn enqueue_ui_disk_persist(path: PathBuf, ui: DiskUiSnapshot) {
    if let Ok(mut map) = in_flight_ui_lock().lock() {
        *map.entry(path.clone()).or_insert(0) += 1;
    }
    BG_DISK_PERSIST_IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
    if ui_persist_tx()
        .send(UiDiskJob::PersistUi {
            path: path.clone(),
            ui,
        })
        .is_err()
    {
        if let Ok(mut map) = in_flight_ui_lock().lock() {
            let cur = map.get(&path).copied().unwrap_or(0);
            if cur <= 1 {
                map.remove(&path);
            } else {
                map.insert(path, cur - 1);
            }
        }
        BG_DISK_PERSIST_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn invalidate_prewarmed_fast_chunks(cp_dir: &Path) {
    if let Ok(mut q) = PREWARMED_FAST_CHUNKS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
    {
        q.retain(|(p, _)| p != cp_dir);
    }
}

pub fn clear_prewarmed_fast_chunks() {
    if let Ok(mut q) = PREWARMED_FAST_CHUNKS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
    {
        q.clear();
    }
}

pub fn prewarm_fast_chunks_async(cp_dir: PathBuf) {
    let already = PREWARMED_FAST_CHUNKS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .is_ok_and(|q| q.iter().any(|(p, _)| p == &cp_dir));
    if already || !cp_dir.join("chunks_fast.rrch").is_file() {
        return;
    }
    let tx = PREWARM_FAST_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<PathBuf>();
        let _ = std::thread::Builder::new()
            .name("rreturn-slot-prewarm".to_owned())
            .spawn(move || {
                while let Ok(dir) = rx.recv() {
                    if let Some(parsed) = read_fast_chunks_file_from_disk(&dir)
                        && let Ok(mut q) = PREWARMED_FAST_CHUNKS
                            .get_or_init(|| Mutex::new(VecDeque::new()))
                            .lock()
                    {
                        q.retain(|(p, _)| p != &dir);
                        while q.len() >= 2 {
                            q.pop_front();
                        }
                        q.push_back((dir, parsed));
                    }
                }
            });
        tx
    });
    let _ = tx.send(cp_dir);
}

pub fn clear_pending_disk_persists() {
    PENDING_DISK_PERSISTS.with(|q| q.borrow_mut().clear());
    clear_prewarmed_fast_chunks();
    clear_all_commit_disk_region_files();
}
