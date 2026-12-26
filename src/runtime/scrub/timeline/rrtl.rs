use horizon_client::fast_hash::FxHashMap;
use horizon_core::{
    geometry::Vec3,
    nbt::{self, Limits as NbtLimits, Tag},
    random::LegacyRandom,
};
use horizon_world::compression::Compression;
use super::scrub_disk_store::scrub_disk_is_open;
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

pub const RRTL_MAGIC: [u8; 4] = *b"RRTL";
pub const RRTL_VERSION: u16 = 2;
pub const RRTL_HEADER_LEN: u64 = 64;
pub const RRTL_SEGMENT_TICKS: usize = 100;
pub const MAX_RRTL_SERVER_RAM_BYTES: usize = 96 * 1024 * 1024;
pub const MAX_RRTL_CLIENT_RAM_BYTES: usize = 32 * 1024 * 1024;
const PARTICLE_LRU_CAP: usize = 16;

pub const RRTL_STREAM_MOBS: u8 = 3;
pub const RRTL_STREAM_PARTICLES: u8 = 6;
pub const RRTL_STREAM_CLIENT_MOBS: u8 = 7;

#[derive(Clone, Copy, Debug)]
pub struct MobPoseRecord {
    pub id: u32,
    pub template_idx: u32,
    pub pos: [f64; 3],
    pub yaw: f32,
    pub body_yaw: f32,
    pub head_yaw: f32,
    pub head_pitch: f32,
    pub limb_position: f32,
    pub limb_speed: f32,
    pub attack_anim: f32,
    pub swell: f32,
    pub health: f32,
    pub alive: bool,
    pub hurt_time: i32,
    pub death_time: i32,
    pub sheared: bool,
    pub color: u8,
    pub size: i32,
    pub profession: u8,
    pub villager_level: i32,
    pub variant: u8,
    pub variant2: u8,
    pub variant3: u8,
    pub age: i32,
    pub sitting: bool,
    pub sitting_pose: bool,
    pub charged: bool,
    pub invisible: bool,
    pub glowing: bool,
    pub fire_ticks: i32,
}

pub fn rrtl_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[derive(Clone, Copy, Debug)]
pub struct RrtlDiskSlice {
    pub offset: u64,
    pub len: u32,
    pub crc32: u32,
}

#[derive(Clone)]
pub enum RrtlBlob {
    RamLz4 {
        data: Vec<u8>,
        raw_len: usize,
    },
    RamZlib {
        data: Vec<u8>,
        raw_len: usize,
    },
    DiskZlib {
        slice: RrtlDiskSlice,
        raw_len: usize,
    },
}

impl RrtlBlob {
    pub fn ram_bytes(&self) -> usize {
        match self {
            Self::RamLz4 { data, .. } | Self::RamZlib { data, .. } => data.len(),
            Self::DiskZlib { .. } => 0,
        }
    }

    pub fn disk_bytes(&self) -> usize {
        match self {
            Self::RamLz4 { .. } | Self::RamZlib { .. } => 0,
            Self::DiskZlib { slice, .. } => slice.len as usize,
        }
    }

    pub fn raw_bytes(&self) -> usize {
        match self {
            Self::RamLz4 { raw_len, .. }
            | Self::RamZlib { raw_len, .. }
            | Self::DiskZlib { raw_len, .. } => *raw_len,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RrtlBranchMeta {
    pub branch_id: u32,
    pub parent_branch_id: Option<u32>,
    pub split_tick: i64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RrtlStats {
    pub active_branch_id: u32,
    pub branch_count: usize,
    pub server_ram_bytes: usize,
    pub server_disk_bytes: usize,
    pub server_raw_bytes: usize,
    pub server_sealed_segments: usize,
    pub client_ram_bytes: usize,
    pub client_disk_bytes: usize,
    pub client_raw_bytes: usize,
    pub client_sealed_segments: usize,
    pub spilled_blobs: usize,
}

struct RrtlDiskFile {
    path: PathBuf,
    file: File,
    write_pos: u64,
    world_seed: i64,
}

impl RrtlDiskFile {
    fn open_fresh(world_root: &Path, world_seed: i64) -> Option<Self> {
        let dir = world_root.join("rreturn");
        fs::create_dir_all(&dir).ok()?;
        let path = dir.join("timeline.rrtl");
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .ok()?;
        let _ = file.try_lock();
        let mut header = [0u8; 64];
        header[0..4].copy_from_slice(&RRTL_MAGIC);
        header[4..6].copy_from_slice(&RRTL_VERSION.to_le_bytes());
        header[6..8].copy_from_slice(&1u16.to_le_bytes());
        header[8..16].copy_from_slice(&world_seed.to_le_bytes());
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        header[16..24].copy_from_slice(&now_ms.to_le_bytes());
        file.write_all(&header).ok()?;
        Some(Self {
            path,
            file,
            write_pos: RRTL_HEADER_LEN,
            world_seed,
        })
    }

    fn append_zlib(
        &mut self,
        seg_id: u64,
        branch_id: u32,
        parent_seg_id: u64,
        stream_kind: u8,
        start_tick: i64,
        end_tick: i64,
        zlib_bytes: &[u8],
    ) -> Option<RrtlDiskSlice> {
        let len = u32::try_from(zlib_bytes.len()).ok()?;
        let crc = rrtl_crc32(zlib_bytes);
        self.file.seek(SeekFrom::Start(self.write_pos)).ok()?;
        let mut frame_hdr = [0u8; 48];
        frame_hdr[0..8].copy_from_slice(&seg_id.to_le_bytes());
        frame_hdr[8..12].copy_from_slice(&branch_id.to_le_bytes());
        frame_hdr[12..20].copy_from_slice(&parent_seg_id.to_le_bytes());
        frame_hdr[20] = stream_kind;
        frame_hdr[21] = Compression::Zlib as u8;
        frame_hdr[24..32].copy_from_slice(&start_tick.to_le_bytes());
        frame_hdr[32..40].copy_from_slice(&end_tick.to_le_bytes());
        frame_hdr[40..44].copy_from_slice(&len.to_le_bytes());
        frame_hdr[44..48].copy_from_slice(&crc.to_le_bytes());
        self.file.write_all(&frame_hdr).ok()?;
        let payload_offset = self.write_pos + 48;
        self.file.write_all(zlib_bytes).ok()?;
        self.write_pos = payload_offset + u64::from(len);
        Some(RrtlDiskSlice {
            offset: payload_offset,
            len,
            crc32: crc,
        })
    }

    fn read_slice(&mut self, slice: RrtlDiskSlice) -> Option<Vec<u8>> {
        self.file.seek(SeekFrom::Start(slice.offset)).ok()?;
        let mut buf = vec![0u8; slice.len as usize];
        self.file.read_exact(&mut buf).ok()?;
        if rrtl_crc32(&buf) != slice.crc32 {
            return None;
        }
        Some(buf)
    }
}

pub struct RrtlClientSegment {
    seg_id: u64,
    start_tick: i64,
    end_tick: i64,
    blob: RrtlBlob,
}

#[derive(Default)]
struct RrtlGlobalStore {
    world_root: Option<PathBuf>,
    world_seed: i64,
    disk: Option<RrtlDiskFile>,
    active_branch_id: u32,
    next_branch_id: u32,
    branches: Vec<RrtlBranchMeta>,
    stats: RrtlStats,
    particle_segments: VecDeque<RrtlClientSegment>,
    particle_lru: VecDeque<(u64, std::sync::Arc<Vec<Vec<ParticleTickState>>>)>,
    client_mob_segments: VecDeque<RrtlClientSegment>,
    client_mob_lru: VecDeque<(u64, std::sync::Arc<Vec<Vec<MobPoseRecord>>>)>,
    prefetch_in_flight: std::collections::HashSet<u64>,
    prefetch_gen: u64,
}

impl RrtlGlobalStore {
    fn ensure_disk(&mut self) -> Option<&mut RrtlDiskFile> {
        if !scrub_disk_is_open() {
            return None;
        }
        if self.disk.is_none() {
            let root = self.world_root.as_ref()?;
            self.disk = RrtlDiskFile::open_fresh(root, self.world_seed);
        }
        self.disk.as_mut()
    }

    fn spill_lz4_to_disk(
        &mut self,
        seg_id: u64,
        branch_id: u32,
        parent_seg_id: u64,
        stream_kind: u8,
        start_tick: i64,
        end_tick: i64,
        lz4_bytes: &[u8],
        raw_len: usize,
    ) -> Option<RrtlBlob> {
        let raw = Compression::Lz4
            .decode(lz4_bytes, raw_len.saturating_add(64).max(64 * 1024 * 1024))
            .ok()?;
        let zlib = Compression::Zlib.encode(&raw).ok()?;
        let disk = self.ensure_disk()?;
        let slice = disk.append_zlib(
            seg_id,
            branch_id,
            parent_seg_id,
            stream_kind,
            start_tick,
            end_tick,
            &zlib,
        )?;
        self.stats.spilled_blobs += 1;
        Some(RrtlBlob::DiskZlib { slice, raw_len })
    }

    fn recompute_client_stats(&mut self) {
        let mut ram = 0usize;
        let mut disk = 0usize;
        let mut raw = 0usize;
        for seg in self
            .particle_segments
            .iter()
            .chain(self.client_mob_segments.iter())
        {
            ram += seg.blob.ram_bytes();
            disk += seg.blob.disk_bytes();
            raw += seg.blob.raw_bytes();
        }
        self.stats.client_ram_bytes = ram;
        self.stats.client_disk_bytes = disk;
        self.stats.client_raw_bytes = raw;
        self.stats.client_sealed_segments = self.particle_segments.len();
    }

    fn spill_client_disk_if_over_ram(&mut self) {
        self.recompute_client_stats();
        if !scrub_disk_is_open() {
            return;
        }
        let plen = self.particle_segments.len();
        let mlen = self.client_mob_segments.len();
        let branch_id = self.active_branch_id;
        let mut ram_now = self.stats.client_ram_bytes;
        if ram_now <= MAX_RRTL_CLIENT_RAM_BYTES {
            return;
        }
        for i in 0..plen.saturating_sub(2) {
            if ram_now <= MAX_RRTL_CLIENT_RAM_BYTES {
                break;
            }
            let (sid, s_t, e_t, raw_opt) = {
                let seg = &self.particle_segments[i];
                match &seg.blob {
                    RrtlBlob::RamLz4 { data, raw_len } => (
                        seg.seg_id,
                        seg.start_tick,
                        seg.end_tick,
                        Some((false, data.clone(), *raw_len)),
                    ),
                    RrtlBlob::RamZlib { data, raw_len } => (
                        seg.seg_id,
                        seg.start_tick,
                        seg.end_tick,
                        Some((true, data.clone(), *raw_len)),
                    ),
                    RrtlBlob::DiskZlib { .. } => (seg.seg_id, seg.start_tick, seg.end_tick, None),
                }
            };
            if let Some((is_zlib, data, rlen)) = raw_opt {
                let freed = data.len();
                let spilled = if is_zlib {
                    self.ensure_disk().and_then(|d| {
                        let slice = d.append_zlib(
                            sid,
                            branch_id,
                            0,
                            RRTL_STREAM_PARTICLES,
                            s_t,
                            e_t,
                            &data,
                        )?;
                        Some(RrtlBlob::DiskZlib { slice, raw_len: rlen })
                    })
                } else {
                    self.spill_lz4_to_disk(
                        sid,
                        branch_id,
                        0,
                        RRTL_STREAM_PARTICLES,
                        s_t,
                        e_t,
                        &data,
                        rlen,
                    )
                };
                if let Some(spilled) = spilled {
                    if is_zlib {
                        self.stats.spilled_blobs += 1;
                    }
                    self.particle_segments[i].blob = spilled;
                    ram_now = ram_now.saturating_sub(freed);
                }
            }
        }
        for i in 0..mlen.saturating_sub(2) {
            if ram_now <= MAX_RRTL_CLIENT_RAM_BYTES {
                break;
            }
            let (sid, s_t, e_t, raw_opt) = {
                let seg = &self.client_mob_segments[i];
                match &seg.blob {
                    RrtlBlob::RamLz4 { data, raw_len } => (
                        seg.seg_id,
                        seg.start_tick,
                        seg.end_tick,
                        Some((false, data.clone(), *raw_len)),
                    ),
                    RrtlBlob::RamZlib { data, raw_len } => (
                        seg.seg_id,
                        seg.start_tick,
                        seg.end_tick,
                        Some((true, data.clone(), *raw_len)),
                    ),
                    RrtlBlob::DiskZlib { .. } => (seg.seg_id, seg.start_tick, seg.end_tick, None),
                }
            };
            if let Some((is_zlib, data, rlen)) = raw_opt {
                let freed = data.len();
                let spilled = if is_zlib {
                    self.ensure_disk().and_then(|d| {
                        let slice = d.append_zlib(
                            sid,
                            branch_id,
                            0,
                            RRTL_STREAM_CLIENT_MOBS,
                            s_t,
                            e_t,
                            &data,
                        )?;
                        Some(RrtlBlob::DiskZlib { slice, raw_len: rlen })
                    })
                } else {
                    self.spill_lz4_to_disk(
                        sid,
                        branch_id,
                        0,
                        RRTL_STREAM_CLIENT_MOBS,
                        s_t,
                        e_t,
                        &data,
                        rlen,
                    )
                };
                if let Some(spilled) = spilled {
                    if is_zlib {
                        self.stats.spilled_blobs += 1;
                    }
                    self.client_mob_segments[i].blob = spilled;
                    ram_now = ram_now.saturating_sub(freed);
                }
            }
        }
        self.recompute_client_stats();
    }

    fn clear_all(&mut self) {
        if let Some(d) = self.disk.take() {
            let path = d.path.clone();
            drop(d);
            let _ = fs::remove_file(path);
        }
        self.particle_segments.clear();
        self.particle_lru.clear();
        self.client_mob_segments.clear();
        self.client_mob_lru.clear();
        self.prefetch_in_flight.clear();
        self.prefetch_gen = self.prefetch_gen.wrapping_add(1);
        self.active_branch_id = 0;
        self.next_branch_id = 1;
        self.branches.clear();
        self.stats = RrtlStats::default();
    }
}

static RRTL_STORE: OnceLock<Mutex<RrtlGlobalStore>> = OnceLock::new();

pub fn rrtl_store() -> &'static Mutex<RrtlGlobalStore> {
    RRTL_STORE.get_or_init(|| {
        Mutex::new(RrtlGlobalStore {
            next_branch_id: 1,
            ..Default::default()
        })
    })
}

pub fn rrtl_configure_world(world_root: &Path, world_seed: i64) {
    if let Ok(mut st) = rrtl_store().lock() {
        let changed = st.world_root.as_deref() != Some(world_root) || st.world_seed != world_seed;
        if changed {
            st.clear_all();
            st.world_root = Some(world_root.to_path_buf());
            st.world_seed = world_seed;
            st.branches.push(RrtlBranchMeta {
                branch_id: 0,
                parent_branch_id: None,
                split_tick: 0,
            });
            st.stats.branch_count = 1;
        }
    }
}

pub fn rrtl_begin_branch(split_tick: i64) -> u32 {
    if let Ok(mut st) = rrtl_store().lock() {
        let parent = st.active_branch_id;
        let next_id = st.next_branch_id;
        st.next_branch_id = st.next_branch_id.wrapping_add(1).max(1);
        st.active_branch_id = next_id;
        st.branches.push(RrtlBranchMeta {
            branch_id: next_id,
            parent_branch_id: Some(parent),
            split_tick,
        });
        st.stats.active_branch_id = next_id;
        st.stats.branch_count = st.branches.len();
        next_id
    } else {
        0
    }
}

pub fn rrtl_active_branch() -> u32 {
    rrtl_store()
        .lock()
        .map(|s| s.active_branch_id)
        .unwrap_or(0)
}

pub fn rrtl_update_server_stats(
    ram_bytes: usize,
    disk_bytes: usize,
    raw_bytes: usize,
    sealed_segments: usize,
) {
    if let Ok(mut st) = rrtl_store().lock() {
        st.stats.server_ram_bytes = ram_bytes;
        st.stats.server_disk_bytes = disk_bytes;
        st.stats.server_raw_bytes = raw_bytes;
        st.stats.server_sealed_segments = sealed_segments;
    }
}

pub fn rrtl_compact_blob_to_zlib_in_ram(blob: &mut RrtlBlob) -> bool {
    let RrtlBlob::RamLz4 { data, raw_len } = blob else {
        return false;
    };
    let max_len = (*raw_len).saturating_add(64).max(64 * 1024 * 1024);
    let Ok(raw) = Compression::Lz4.decode(data, max_len) else {
        return false;
    };
    let Ok(zlib) = Compression::Zlib.encode(&raw) else {
        return false;
    };
    if zlib.len() >= data.len() {
        return false;
    }
    *blob = RrtlBlob::RamZlib {
        data: zlib,
        raw_len: *raw_len,
    };
    true
}

pub fn rrtl_spill_server_blob(
    seg_id: u64,
    branch_id: u32,
    parent_seg_id: u64,
    start_tick: i64,
    end_tick: i64,
    blob: &mut RrtlBlob,
) -> bool {
    if !scrub_disk_is_open() {
        return false;
    }
    match blob {
        RrtlBlob::RamLz4 { data, raw_len } => {
            let raw_len = *raw_len;
            let Ok(raw) = Compression::Lz4
                .decode(data, raw_len.saturating_add(64).max(64 * 1024 * 1024))
            else {
                return false;
            };
            let Ok(zlib) = Compression::Zlib.encode(&raw) else {
                return false;
            };
            if let Ok(mut st) = rrtl_store().lock()
                && let Some(disk) = st.ensure_disk()
                && let Some(slice) = disk.append_zlib(
                    seg_id,
                    branch_id,
                    parent_seg_id,
                    RRTL_STREAM_MOBS,
                    start_tick,
                    end_tick,
                    &zlib,
                )
            {
                st.stats.spilled_blobs += 1;
                *blob = RrtlBlob::DiskZlib { slice, raw_len };
                return true;
            }
        }
        RrtlBlob::RamZlib { data, raw_len } => {
            let raw_len = *raw_len;
            if let Ok(mut st) = rrtl_store().lock()
                && let Some(disk) = st.ensure_disk()
                && let Some(slice) = disk.append_zlib(
                    seg_id,
                    branch_id,
                    parent_seg_id,
                    RRTL_STREAM_MOBS,
                    start_tick,
                    end_tick,
                    data,
                )
            {
                st.stats.spilled_blobs += 1;
                *blob = RrtlBlob::DiskZlib { slice, raw_len };
                return true;
            }
        }
        RrtlBlob::DiskZlib { .. } => return false,
    }
    false
}

pub fn rrtl_decode_blob_raw(blob: &RrtlBlob) -> Option<Vec<u8>> {
    match blob {
        RrtlBlob::RamLz4 { data, raw_len } => Compression::Lz4
            .decode(data, raw_len.saturating_add(64).max(64 * 1024 * 1024))
            .ok(),
        RrtlBlob::RamZlib { data, raw_len } => Compression::Zlib
            .decode(data, raw_len.saturating_add(64).max(64 * 1024 * 1024))
            .ok(),
        RrtlBlob::DiskZlib { slice, raw_len } => {
            let zlib = {
                let mut st = rrtl_store().lock().ok()?;
                st.disk.as_mut()?.read_slice(*slice)?
            };
            Compression::Zlib
                .decode(&zlib, raw_len.saturating_add(64).max(64 * 1024 * 1024))
                .ok()
        }
    }
}

pub fn rrtl_blob_to_lz4_pair(blob: &RrtlBlob) -> Option<(Vec<u8>, usize)> {
    match blob {
        RrtlBlob::RamLz4 { data, raw_len } => Some((data.clone(), *raw_len)),
        RrtlBlob::RamZlib { .. } | RrtlBlob::DiskZlib { .. } => {
            let raw = rrtl_decode_blob_raw(blob)?;
            let raw_len = raw.len();
            let data = Compression::Lz4.encode(&raw).unwrap_or(raw);
            Some((data, raw_len))
        }
    }
}

pub fn rrtl_compact_client_segments_bg() {
    let keep_lz4 = 1usize;
    let (pgen, jobs) = {
        let Ok(st) = rrtl_store().lock() else {
            return;
        };
        let mut jobs: Vec<(bool, u64, Vec<u8>, usize)> = Vec::new();
        let plen = st.particle_segments.len();
        if plen > keep_lz4 {
            for seg in st.particle_segments.iter().take(plen - keep_lz4) {
                if let RrtlBlob::RamLz4 { data, raw_len } = &seg.blob {
                    jobs.push((false, seg.seg_id, data.clone(), *raw_len));
                }
            }
        }
        let mlen = st.client_mob_segments.len();
        if mlen > keep_lz4 {
            for seg in st.client_mob_segments.iter().take(mlen - keep_lz4) {
                if let RrtlBlob::RamLz4 { data, raw_len } = &seg.blob {
                    jobs.push((true, seg.seg_id, data.clone(), *raw_len));
                }
            }
        }
        (st.prefetch_gen, jobs)
    };
    let mut results: Vec<(bool, u64, Vec<u8>, usize)> = Vec::with_capacity(jobs.len());
    for (is_mob, seg_id, lz4, raw_len) in jobs {
        let max_len = raw_len.saturating_add(64).max(64 * 1024 * 1024);
        let Ok(raw) = Compression::Lz4.decode(&lz4, max_len) else {
            continue;
        };
        let Ok(zlib) = Compression::Zlib.encode(&raw) else {
            continue;
        };
        if zlib.len() < lz4.len() {
            results.push((is_mob, seg_id, zlib, raw_len));
        }
    }
    if let Ok(mut st) = rrtl_store().lock() {
        if st.prefetch_gen == pgen {
            for (is_mob, seg_id, zlib, raw_len) in results {
                let segs = if is_mob {
                    &mut st.client_mob_segments
                } else {
                    &mut st.particle_segments
                };
                if let Some(seg) = segs.iter_mut().find(|s| s.seg_id == seg_id)
                    && matches!(seg.blob, RrtlBlob::RamLz4 { .. })
                {
                    seg.blob = RrtlBlob::RamZlib {
                        data: zlib,
                        raw_len,
                    };
                }
            }
        }
        st.spill_client_disk_if_over_ram();
    }
}

pub fn rrtl_memory_stats() -> RrtlStats {
    rrtl_store()
        .lock()
        .map(|s| s.stats)
        .unwrap_or_default()
}

pub fn rrtl_clear_all() {
    if let Ok(mut st) = rrtl_store().lock() {
        st.clear_all();
    }
}

