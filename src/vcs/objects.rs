use super::store::{read_commit, read_head};
use super::types::{CommitRecord, GcStats, HeadState};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    time::{SystemTime, UNIX_EPOCH},
};

static TMP_NONCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStatStamp {
    len: u64,
    mtime_nanos: i128,
    ctime_nanos: i128,
    ino: u64,
}

const RACY_STAT_GUARD_NANOS: i128 = 2_000_000_000;
const MAX_LIVE_FILE_SHA_CACHE: usize = 4096;

static LIVE_FILE_SHA_CACHE: OnceLock<Mutex<HashMap<PathBuf, (FileStatStamp, String)>>> =
    OnceLock::new();

fn live_file_sha_cache() -> &'static Mutex<HashMap<PathBuf, (FileStatStamp, String)>> {
    LIVE_FILE_SHA_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn read_file_stat_stamp(meta: &fs::Metadata) -> FileStatStamp {
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0);
    #[cfg(unix)]
    let (ctime_nanos, ino) = {
        use std::os::unix::fs::MetadataExt;
        let c = i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec());
        (c, meta.ino())
    };
    #[cfg(not(unix))]
    let (ctime_nanos, ino) = (mtime_nanos, 0u64);
    FileStatStamp {
        len: meta.len(),
        mtime_nanos,
        ctime_nanos,
        ino,
    }
}

fn record_live_file_sha(path: &Path, sha: &str) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    let stamp = read_file_stat_stamp(&meta);
    if let Ok(mut map) = live_file_sha_cache().lock() {
        if map.len() >= MAX_LIVE_FILE_SHA_CACHE && !map.contains_key(path) {
            map.clear();
        }
        map.insert(path.to_path_buf(), (stamp, sha.to_owned()));
    }
}

fn read_full_or_eof(f: &mut fs::File, buf: &mut [u8]) -> io::Result<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        match f.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

fn files_equal_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    let mut fa = fs::File::open(a)?;
    let mut fb = fs::File::open(b)?;
    let mut ba = [0u8; 64 * 1024];
    let mut bb = [0u8; 64 * 1024];
    loop {
        let na = read_full_or_eof(&mut fa, &mut ba)?;
        let nb = read_full_or_eof(&mut fb, &mut bb)?;
        if na != nb {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
        if ba[..na] != bb[..nb] {
            return Ok(false);
        }
    }
}

fn file_matches_object_stat_cached(
    path: &Path,
    obj: &Path,
    expected_len: u64,
    expected_sha: &str,
    force: bool,
) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() != expected_len {
        return false;
    }
    let stamp = read_file_stat_stamp(&meta);
    if !force {
        let now_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as i128)
            .unwrap_or(0);
        let racy = now_nanos <= 0
            || (now_nanos - stamp.mtime_nanos).abs() < RACY_STAT_GUARD_NANOS
            || (now_nanos - stamp.ctime_nanos).abs() < RACY_STAT_GUARD_NANOS;
        if !racy
            && let Ok(map) = live_file_sha_cache().lock()
            && let Some((c_stamp, c_sha)) = map.get(path)
            && *c_stamp == stamp
        {
            return c_sha == expected_sha;
        }
    }
    match files_equal_bytes(path, obj) {
        Ok(true) => {
            if let Ok(mut map) = live_file_sha_cache().lock() {
                if map.len() >= MAX_LIVE_FILE_SHA_CACHE && !map.contains_key(path) {
                    map.clear();
                }
                map.insert(path.to_path_buf(), (stamp, expected_sha.to_owned()));
            }
            true
        }
        _ => false,
    }
}

const SHA256_INIT: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

struct Sha256State {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bits: u64,
}

impl Sha256State {
    fn new() -> Self {
        Self {
            h: SHA256_INIT,
            buf: [0u8; 64],
            buf_len: 0,
            total_bits: 0,
        }
    }

    fn compress(h: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (dst, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(v);
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bits = self.total_bits.wrapping_add((data.len() as u64).wrapping_mul(8));
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let blk = self.buf;
                Self::compress(&mut self.h, &blk);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let blk: [u8; 64] = data[..64].try_into().unwrap();
            Self::compress(&mut self.h, &blk);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finish(mut self) -> String {
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..].fill(0);
            let blk = self.buf;
            Self::compress(&mut self.h, &blk);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&self.total_bits.to_be_bytes());
        let blk = self.buf;
        Self::compress(&mut self.h, &blk);
        let mut out = String::with_capacity(64);
        for word in self.h {
            out.push_str(&format!("{word:08x}"));
        }
        out
    }
}

pub fn sha256_bytes(data: &[u8]) -> String {
    let mut s = Sha256State::new();
    s.update(data);
    s.finish()
}

pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut s = Sha256State::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        s.update(&buf[..n]);
    }
    Ok(s.finish())
}

pub fn rreturn_dir(world_root: &Path) -> PathBuf {
    world_root.join("rreturn")
}

pub fn objects_dir(world_root: &Path) -> PathBuf {
    rreturn_dir(world_root).join("objects")
}

pub fn object_path(world_root: &Path, sha256: &str) -> PathBuf {
    let prefix = if sha256.len() >= 2 { &sha256[..2] } else { "00" };
    objects_dir(world_root).join(prefix).join(sha256)
}

pub fn commits_dir(world_root: &Path) -> PathBuf {
    rreturn_dir(world_root).join("commits")
}

pub fn commit_dir(world_root: &Path, id: &str) -> PathBuf {
    commits_dir(world_root).join(id)
}

pub fn commit_meta_path(world_root: &Path, id: &str) -> PathBuf {
    commit_dir(world_root, id).join("commit.json")
}

pub fn commit_tree_dir(world_root: &Path, id: &str) -> PathBuf {
    commit_dir(world_root, id).join("tree")
}

pub fn commit_thumb_path(world_root: &Path, id: &str) -> PathBuf {
    commit_dir(world_root, id).join("thumb.png")
}

pub fn refs_heads_dir(world_root: &Path) -> PathBuf {
    rreturn_dir(world_root).join("refs").join("heads")
}

pub fn branch_ref_path(world_root: &Path, name: &str) -> PathBuf {
    refs_heads_dir(world_root).join(format!("{name}.ref"))
}

pub fn head_file_path(world_root: &Path) -> PathBuf {
    rreturn_dir(world_root).join("HEAD.json")
}

pub fn is_valid_rel_blob_path(rel: &str) -> bool {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') {
        return false;
    }
    rel.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

pub fn is_world_save_rel_path(rel: &str) -> bool {
    rel == "level.dat"
        || rel.starts_with("players/")
        || rel.starts_with("data/")
        || rel.starts_with("dimensions/")
        || rel.starts_with("generated/")
}

pub fn atomic_write_file(target: &Path, content: &[u8]) -> io::Result<()> {
    let Some(parent) = target.parent() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "missing parent"));
    };
    fs::create_dir_all(parent)?;
    let fname = target.file_name().and_then(|s| s.to_str()).unwrap_or("tmp");
    let nonce = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{fname}.tmp.{}.{}", std::process::id(), nonce));
    let write_res = (|| -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(content)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

pub fn store_object_bytes(world_root: &Path, data: &[u8]) -> io::Result<String> {
    let sha = sha256_bytes(data);
    let dst = object_path(world_root, &sha);
    if !dst.is_file() {
        atomic_write_file(&dst, data)?;
    }
    Ok(sha)
}

pub fn file_len_and_mtime_nanos(path: &Path) -> io::Result<(u64, i128)> {
    let meta = fs::metadata(path)?;
    let nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0);
    Ok((meta.len(), nanos))
}

pub fn ingest_file_to_store(
    world_root: &Path,
    src_path: &Path,
    rel_key: &str,
    stat_cache: &mut HashMap<String, (u64, i128, String)>,
) -> io::Result<String> {
    let (len, mtime) = file_len_and_mtime_nanos(src_path)?;
    if let Some((c_len, c_mtime, c_sha)) = stat_cache.get(rel_key)
        && *c_len == len
        && *c_mtime == mtime
        && object_path(world_root, c_sha).is_file()
    {
        return Ok(c_sha.clone());
    }
    let sha = sha256_file(src_path)?;
    let obj = object_path(world_root, &sha);
    if !obj.is_file() {
        if let Some(parent) = obj.parent() {
            fs::create_dir_all(parent)?;
        }
        let nonce = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let tmp = obj
            .parent()
            .unwrap()
            .join(format!(".{sha}.tmp.{}.{}", std::process::id(), nonce));
        if let Err(e) = fs::copy(src_path, &tmp) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&tmp, &obj) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }
    stat_cache.insert(rel_key.to_owned(), (len, mtime, sha.clone()));
    record_live_file_sha(src_path, &sha);
    Ok(sha)
}

pub fn link_object_to_path(world_root: &Path, sha256: &str, dst: &Path) -> io::Result<()> {
    let obj = object_path(world_root, sha256);
    if !obj.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("missing vcs object {sha256}"),
        ));
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if dst.exists() {
        let _ = fs::remove_file(dst);
    }
    if fs::hard_link(&obj, dst).is_err() {
        fs::copy(&obj, dst)?;
    }
    Ok(())
}

pub fn write_commit_tree_files(
    world_root: &Path,
    commit_id: &str,
    blobs: &BTreeMap<String, String>,
) -> io::Result<PathBuf> {
    let cdir = commit_dir(world_root, commit_id);
    fs::create_dir_all(&cdir)?;
    let nonce = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let staging = cdir.join(format!(".tree.staging.{}.{}", std::process::id(), nonce));
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    fs::create_dir_all(&staging)?;
    let res = (|| -> io::Result<()> {
        for (rel, sha) in blobs {
            if !is_valid_rel_blob_path(rel) {
                continue;
            }
            link_object_to_path(world_root, sha, &staging.join(rel))?;
        }
        Ok(())
    })();
    if let Err(e) = res {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    let tree_dir = commit_tree_dir(world_root, commit_id);
    let backup = cdir.join(format!(".tree.bak.{}.{}", std::process::id(), nonce));
    let had = tree_dir.exists();
    if had && let Err(e) = fs::rename(&tree_dir, &backup) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    if let Err(e) = fs::rename(&staging, &tree_dir) {
        if had {
            let _ = fs::rename(&backup, &tree_dir);
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    if had {
        let _ = fs::remove_dir_all(&backup);
    }
    Ok(tree_dir)
}

pub fn materialize_commit_tree(world_root: &Path, record: &CommitRecord) -> io::Result<PathBuf> {
    let tree_dir = commit_tree_dir(world_root, &record.id);
    if tree_dir.join("checkpoint.rrsn").is_file() {
        return Ok(tree_dir);
    }
    write_commit_tree_files(world_root, &record.id, &record.blobs)
}

pub fn read_commit_blob_bytes(world_root: &Path, record: &CommitRecord, rel: &str) -> Option<Vec<u8>> {
    let sha = record.blobs.get(rel)?;
    fs::read(object_path(world_root, sha)).ok()
}

fn prune_extra_world_files_in(
    prefix: &str,
    live_dir: &Path,
    expected_blobs: &BTreeMap<String, String>,
    rel_prefix: &str,
) -> (usize, bool) {
    if !live_dir.is_dir() {
        return (0, false);
    }
    let mut removed = 0usize;
    let mut mca_changed = false;
    let Ok(entries) = fs::read_dir(live_dir) else {
        return (0, false);
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let rel = if rel_prefix.is_empty() {
            format!("{prefix}/{name}")
        } else {
            format!("{rel_prefix}/{name}")
        };
        if p.is_dir() {
            let (r, mc) = prune_extra_world_files_in(prefix, &p, expected_blobs, &rel);
            removed += r;
            mca_changed |= mc;
        } else if p.is_file() && !expected_blobs.contains_key(&rel) && fs::remove_file(&p).is_ok() {
            removed += 1;
            if p.extension().and_then(|e| e.to_str()) == Some("mca") {
                mca_changed = true;
            }
        }
    }
    (removed, mca_changed)
}

pub fn restore_commit_world_files(
    world_root: &Path,
    record: &CommitRecord,
    force: bool,
) -> io::Result<(usize, bool)> {
    let mut changed = 0usize;
    let mut mca_changed = false;

    for dir_name in ["players", "data", "dimensions", "generated"] {
        let (rem, mc) = prune_extra_world_files_in(
            dir_name,
            &world_root.join(dir_name),
            &record.blobs,
            dir_name,
        );
        changed += rem;
        mca_changed |= mc;
    }

    for (rel, sha) in &record.blobs {
        if !is_valid_rel_blob_path(rel) || !is_world_save_rel_path(rel) {
            continue;
        }
        let obj = object_path(world_root, sha);
        if !obj.is_file() {
            continue;
        }
        let dst = world_root.join(rel);
        let skip = if dst.is_file() {
            if let Ok(m_obj) = obj.metadata() {
                file_matches_object_stat_cached(&dst, &obj, m_obj.len(), sha, force)
            } else {
                false
            }
        } else {
            false
        };
        if skip {
            continue;
        }
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        // Copy (never hardlink) into live world_root so future Horizon writes never mutate objects/.
        let nonce = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let fname = dst.file_name().and_then(|s| s.to_str()).unwrap_or("file");
        let tmp = dst
            .parent()
            .unwrap()
            .join(format!(".{fname}.restore.{}.{}", std::process::id(), nonce));
        if let Err(e) = fs::copy(&obj, &tmp) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&tmp, &dst) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        record_live_file_sha(&dst, sha);
        changed += 1;
        if dst.extension().and_then(|e| e.to_str()) == Some("mca") {
            mca_changed = true;
        }
    }

    Ok((changed, mca_changed))
}

pub fn gc_unreachable_objects(world_root: &Path, protected_commits: &[String]) -> GcStats {
    let mut stats = GcStats::default();
    let mut seeds: VecDeque<String> = VecDeque::new();
    match read_head(world_root) {
        HeadState::Detached { commit } => seeds.push_back(commit),
        HeadState::Branch { .. } | HeadState::None => {}
    }

    if let Ok(entries) = fs::read_dir(refs_heads_dir(world_root)) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("ref")
                && let Ok(text) = fs::read_to_string(&p)
                && let Ok(r) = serde_json::from_str::<super::types::BranchRef>(&text)
                && let Some(c) = r.commit
            {
                seeds.push_back(c);
            }
        }
    }

    let protected_set: HashSet<String> = protected_commits.iter().cloned().collect();
    for p in &protected_set {
        seeds.push_back(p.clone());
    }

    let mut alive_commits: HashSet<String> = HashSet::new();
    let mut alive_blobs: HashSet<String> = HashSet::new();

    while let Some(cid) = seeds.pop_front() {
        if cid.is_empty() || !alive_commits.insert(cid.clone()) {
            continue;
        }
        if let Some(rec) = read_commit(world_root, &cid) {
            for sha in rec.blobs.values() {
                alive_blobs.insert(sha.clone());
            }
            if let Some(parent) = rec.parent {
                seeds.push_back(parent);
            }
        }
    }

    stats.alive_commits = alive_commits.len();
    stats.alive_objects = alive_blobs.len();

    if let Ok(entries) = fs::read_dir(commits_dir(world_root)) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if !alive_commits.contains(&name)
                && !protected_set.contains(&name)
                && fs::remove_dir_all(entry.path()).is_ok()
            {
                stats.removed_commits += 1;
            }
        }
    }

    if let Ok(shards) = fs::read_dir(objects_dir(world_root)) {
        for shard in shards.flatten() {
            let sp = shard.path();
            if !sp.is_dir() {
                continue;
            }
            if let Ok(objs) = fs::read_dir(&sp) {
                for obj in objs.flatten() {
                    let op = obj.path();
                    let name = obj.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') || !op.is_file() {
                        continue;
                    }
                    if !alive_blobs.contains(&name) {
                        let sz = op.metadata().map(|m| m.len()).unwrap_or(0);
                        if fs::remove_file(&op).is_ok() {
                            stats.removed_objects += 1;
                            stats.reclaimed_bytes = stats.reclaimed_bytes.saturating_add(sz);
                        }
                    }
                }
            }
            if fs::read_dir(&sp).is_ok_and(|mut it| it.next().is_none()) {
                let _ = fs::remove_dir(&sp);
            }
        }
    }

    stats
}
