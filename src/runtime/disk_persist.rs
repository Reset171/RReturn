use super::super::{Dim, Game};
use super::disk_schema::*;
use super::persistence::*;
use super::rrbin::*;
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
use horizon_mod_runtime::attachments::Attachments;
use horizon_world::{compression::Compression, nbt::Tag, registry::BlockRegistry};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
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
const RRCH_VERSION: u16 = 1;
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
static SLOT_DISK_REGION_FILES: OnceLock<Mutex<HashMap<String, HashSet<PathBuf>>>> = OnceLock::new();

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

fn slot_region_map() -> &'static Mutex<HashMap<String, HashSet<PathBuf>>> {
    SLOT_DISK_REGION_FILES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn get_slot_disk_region_files(slot: &str) -> Option<HashSet<PathBuf>> {
    slot_region_map()
        .lock()
        .ok()
        .and_then(|m| m.get(slot).cloned())
}

pub fn set_slot_disk_region_files(slot: &str, files: HashSet<PathBuf>) {
    if let Ok(mut m) = slot_region_map().lock() {
        m.insert(slot.to_owned(), files);
    }
}

pub fn clear_slot_disk_region_files(slot: &str) {
    if let Ok(mut m) = slot_region_map().lock() {
        m.remove(slot);
    }
}

fn clear_all_slot_disk_region_files() {
    if let Ok(mut m) = slot_region_map().lock() {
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

struct PendingDiskPersist {
    slot: String,
    world_root: PathBuf,
    snap: Arc<TimelineSnapshot>,
}

std::thread_local! {
    static PENDING_DISK_PERSISTS: RefCell<VecDeque<PendingDiskPersist>> =
        const { RefCell::new(VecDeque::new()) };
}

pub struct DiskSlotPersistJob {
    pub world_root: PathBuf,
    pub slot: String,
    pub game_time: i64,
    pub saved_at_unix: u64,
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
    pub entities_by_dim: Vec<(Dim, LevelShape, Vec<((i32, i32), Vec<Tag>)>)>,
    pub registry: &'static BlockRegistry,
    pub biomes: Arc<Biomes>,
    pub save_tables: Option<Arc<SaveTables>>,
}

enum BgDiskJob {
    PersistSlot(Box<DiskSlotPersistJob>),
    PersistUi {
        path: PathBuf,
        ui: DiskUiSnapshot,
    },
    FlushBarrier(mpsc::SyncSender<()>),
}

static DISK_PERSIST_TX: OnceLock<mpsc::Sender<BgDiskJob>> = OnceLock::new();

fn disk_persist_tx() -> &'static mpsc::Sender<BgDiskJob> {
    DISK_PERSIST_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<BgDiskJob>();
        let _ = std::thread::Builder::new()
            .name("rreturn-disk-persist".to_owned())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        BgDiskJob::PersistSlot(slot_job) => {
                            let t0 = Instant::now();
                            worker_process_persist_slot(*slot_job);
                            BG_DISK_PERSIST_LAST_NS.store(
                                t0.elapsed().as_nanos().min(u64::MAX as u128) as u64,
                                Ordering::Relaxed,
                            );
                            BG_DISK_PERSIST_IN_FLIGHT.fetch_sub(1, Ordering::Release);
                        }
                        BgDiskJob::PersistUi { path, ui } => {
                            let _ = write_rrui_file(&path, &ui);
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

fn collect_staging_region_files(world_root: &Path, staging_dir: &Path) -> HashSet<PathBuf> {
    let mut region_files = HashSet::new();
    let subfolders = ["region", "entities", "poi"];
    let dims = [
        "dimensions/minecraft/overworld",
        "dimensions/minecraft/the_nether",
        "dimensions/minecraft/the_end",
    ];
    for dim_path in dims {
        for sub in subfolders {
            let sdir = staging_dir.join(dim_path).join(sub);
            if !sdir.is_dir() {
                continue;
            }
            if let Ok(entries) = fs::read_dir(&sdir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file()
                        && let Some(name) = p.file_name()
                    {
                        region_files.insert(world_root.join(dim_path).join(sub).join(name));
                    }
                }
            }
        }
    }
    region_files
}

fn worker_process_persist_slot(mut job: DiskSlotPersistJob) {
    let clean = job.slot.trim().to_owned();
    if !is_valid_slot_name(&clean) {
        return;
    }
    let cp_dir = slot_dir(&job.world_root, &clean);
    let Some(parent_dir) = cp_dir.parent() else {
        return;
    };
    if fs::create_dir_all(parent_dir).is_err() {
        return;
    }
    let tag_name = if clean == "default" {
        "checkpoint"
    } else {
        clean.as_str()
    };
    let staging_dir = parent_dir.join(format!(".{tag_name}.staging"));
    let backup_dir = parent_dir.join(format!(".{tag_name}.bak"));
    if staging_dir.exists() && fs::remove_dir_all(&staging_dir).is_err() {
        return;
    }

    let write_stage = (|| -> std::io::Result<()> {
        fs::create_dir_all(&staging_dir)?;

        {
            set_bg_disk_copying_world(true);
            let _guard = BgWorldCopyGuard;
            let level_dat = job.world_root.join("level.dat");
            if !level_dat.is_file() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "level.dat missing",
                ));
            }
            try_copy_file_preserve_mtime(&level_dat, &staging_dir.join("level.dat"))?;
            try_copy_dir_recursive(&job.world_root.join("players"), &staging_dir.join("players"))?;
            try_copy_dir_recursive(&job.world_root.join("data"), &staging_dir.join("data"))?;
            try_copy_dir_recursive(
                &job.world_root.join("dimensions"),
                &staging_dir.join("dimensions"),
            )?;
            try_copy_dir_recursive(
                &job.world_root.join("generated"),
                &staging_dir.join("generated"),
            )?;
        }

        for (dim, _) in &job.chunks_by_dim {
            let dim_root = dimension_dir(&staging_dir, dim.id());
            let _ = fs::create_dir_all(&dim_root);
        }

        for (dim, shape, ents) in job.entities_by_dim {
            if ents.is_empty() {
                continue;
            }
            let dim_root = dimension_dir(&staging_dir, dim.id());
            let _ = fs::create_dir_all(&dim_root);
            let sd = SaveDir::new(dim_root, shape);
            let _ = sd.save_entities(ents);
        }

        for (dim, shape, chunks) in job.anvil_chunks_by_dim {
            if chunks.is_empty() {
                continue;
            }
            let dim_root = dimension_dir(&staging_dir, dim.id());
            let _ = fs::create_dir_all(&dim_root);
            let sd = SaveDir::new(dim_root, shape);
            if let Some(tables) = &job.save_tables {
                let _ = sd.tables.set(Arc::clone(tables));
            }
            let _ = sd.save(&chunks, job.registry, &job.biomes);
        }

        if let Some(fast_bytes) =
            encode_fast_chunks_payload(&job.chunks_by_dim, &job.fast_meta_by_dim)
        {
            let mut f = fs::File::create(staging_dir.join("chunks_fast.rrch"))?;
            f.write_all(&fast_bytes)?;
        }

        let region_set = collect_staging_region_files(&job.world_root, &staging_dir);
        let mut rel_regions: Vec<String> = region_set
            .iter()
            .filter_map(|p| {
                p.strip_prefix(&job.world_root)
                    .ok()
                    .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            })
            .collect();
        rel_regions.sort_unstable();
        job.core_meta.region_files = rel_regions;

        write_dat(&staging_dir.join("rreturn_globals.dat"), job.globals_tag)
            .map_err(|e| std::io::Error::other(e.to_string()))?;

        write_rrsn_file(
            &staging_dir.join("checkpoint.rrsn"),
            job.game_time,
            job.saved_at_unix,
            job.core_meta.guests.len() as u32,
            &job.core_meta,
            &job.levels_meta,
        )?;

        let existing_ui = cp_dir.join("ui.rrsn");
        if existing_ui.is_file() && !staging_dir.join("ui.rrsn").is_file() {
            let _ = try_copy_file_preserve_mtime(&existing_ui, &staging_dir.join("ui.rrsn"));
        }
        set_slot_disk_region_files(&clean, region_set);
        Ok(())
    })();

    if write_stage.is_err() {
        let _ = fs::remove_dir_all(&staging_dir);
        return;
    }

    if backup_dir.exists() && fs::remove_dir_all(&backup_dir).is_err() {
        let _ = fs::remove_dir_all(&staging_dir);
        return;
    }

    let had_existing = cp_dir.exists();
    if had_existing && fs::rename(&cp_dir, &backup_dir).is_err() {
        let _ = fs::remove_dir_all(&staging_dir);
        return;
    }

    if fs::rename(&staging_dir, &cp_dir).is_err() {
        if had_existing {
            let _ = fs::rename(&backup_dir, &cp_dir);
        }
        let _ = fs::remove_dir_all(&staging_dir);
        return;
    }

    if had_existing {
        let _ = fs::remove_dir_all(&backup_dir);
    }
}

pub fn enqueue_pending_disk_persist(world_root: &Path, slot: &str, snap: Arc<TimelineSnapshot>) {
    let clean = slot.trim().to_owned();
    if !is_valid_slot_name(&clean) {
        return;
    }
    let wr = world_root.to_path_buf();
    PENDING_DISK_PERSISTS.with(|q| {
        let mut q = q.borrow_mut();
        q.retain(|p| p.slot != clean);
        q.push_back(PendingDiskPersist {
            slot: clean,
            world_root: wr,
            snap,
        });
    });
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

fn dispatch_one_pending_disk_persist(game: &mut Game<'_>, item: PendingDiskPersist) {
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
        game.save_portal_arrivals();
        game.raiding.raids.dirty = true;
        game.save_raids();
        game.save_fight();
        game.save_wandering_trader();
        let _ = game.save_game_metadata();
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
                let ents = game.rreturn_entity_chunks_for_keys(&keys);
                let dirty_chunks = game.with_entities(
                    game.world
                        .modified
                        .iter()
                        .filter_map(|k| lsnap.chunks.get(k)),
                );
                anvil_chunks_by_dim.push((dim, game.save.shape, dirty_chunks));
                entities_by_dim.push((dim, game.save.shape, ents));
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
                let ents = game.rreturn_entity_chunks_for_keys(&keys);
                let dirty_chunks = game.with_entities(
                    game.world
                        .modified
                        .iter()
                        .filter_map(|k| lsnap.chunks.get(k)),
                );
                anvil_chunks_by_dim.push((dim, game.save.shape, dirty_chunks));
                entities_by_dim.push((dim, game.save.shape, ents));
                let _ = game.enter_level(orig_dim);
            }
        } else if dim == orig_dim {
            let chunks: Vec<Arc<Chunk>> = lsnap.chunks.values().cloned().collect();
            anvil_chunks_by_dim.push((dim, game.save.shape, chunks));
        }
    }

    let saved_at_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let core_meta = build_disk_core_meta(&item.world_root, &item.slot, saved_at_unix, snap);
    let levels_meta = build_disk_levels_meta(snap);
    let globals_tag = build_rreturn_globals_tag(snap, Some(game.res.facts()));

    let job = DiskSlotPersistJob {
        world_root: item.world_root,
        slot: item.slot,
        game_time: snap.game_time,
        saved_at_unix,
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

    BG_DISK_PERSIST_IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
    if disk_persist_tx()
        .send(BgDiskJob::PersistSlot(Box::new(job)))
        .is_err()
    {
        BG_DISK_PERSIST_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn dispatch_pending_disk_persists(game: &mut Game<'_>) {
    let next = PENDING_DISK_PERSISTS.with(|q| q.borrow_mut().pop_front());
    if let Some(item) = next {
        dispatch_one_pending_disk_persist(game, item);
    }
}

pub fn flush_and_wait_disk_persists(game: &mut Game<'_>) {
    loop {
        let next = PENDING_DISK_PERSISTS.with(|q| q.borrow_mut().pop_front());
        match next {
            Some(item) => dispatch_one_pending_disk_persist(game, item),
            None => break,
        }
    }
    flush_background_disk_worker_only();
}

pub fn flush_background_disk_worker_only() {
    let (tx, rx) = mpsc::sync_channel(1);
    if disk_persist_tx().send(BgDiskJob::FlushBarrier(tx)).is_ok() {
        let _ = rx.recv();
    }
}

pub fn enqueue_ui_disk_persist(path: PathBuf, ui: DiskUiSnapshot) {
    BG_DISK_PERSIST_IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
    if disk_persist_tx()
        .send(BgDiskJob::PersistUi { path, ui })
        .is_err()
    {
        BG_DISK_PERSIST_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn clear_pending_disk_persists() {
    PENDING_DISK_PERSISTS.with(|q| q.borrow_mut().clear());
    clear_all_slot_disk_region_files();
}
