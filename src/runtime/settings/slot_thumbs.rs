use super::super::Game;
use super::super::screenshot_writer::rreturn_thumb::{
    rreturn_decode_png_rgba, rreturn_encode_png_rgba, ThumbExt,
};
use super::settings_ui_state::is_world_settings_ui_open;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const SLOT_THUMB_W: u32 = 240;
pub const SLOT_THUMB_H: u32 = 135;
const SLOT_THUMB_LRU_CAP: usize = 48;
const SLOT_THUMB_SENTINEL: &str = "__rreturn_slot_thumb_capture__.png";

#[derive(Clone)]
struct PendingThumbCapture {
    world_root: PathBuf,
    commit_id: String,
    hide_ui: bool,
}

enum ThumbWorkerJob {
    EncodeAndSave {
        world_root: PathBuf,
        commit_id: String,
        src_w: u32,
        src_h: u32,
        src_rgba: Vec<u8>,
    },
    LoadFromDisk {
        world_root: PathBuf,
        commit_id: String,
    },
}

enum ThumbWorkerDone {
    Ready {
        commit_id: String,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    Missing {
        commit_id: String,
    },
}

struct ActiveThumbCapture {
    world_root: PathBuf,
    commit_id: String,
    hide_ui: bool,
    hide_ui_frames: u8,
    submitted: bool,
    started_at: Instant,
}

#[derive(Default)]
struct ClientThumbCache {
    active_world: Option<PathBuf>,
    active_capture: Option<ActiveThumbCapture>,
    uploaded: HashMap<String, String>,
    lru: VecDeque<String>,
    in_flight: HashSet<String>,
    missing: HashSet<String>,
}

static PENDING_THUMB_CAPTURES: OnceLock<Mutex<VecDeque<PendingThumbCapture>>> = OnceLock::new();
static THUMB_WORKER: OnceLock<(mpsc::Sender<ThumbWorkerJob>, Mutex<mpsc::Receiver<ThumbWorkerDone>>)> =
    OnceLock::new();

thread_local! {
    static CLIENT_THUMB_CACHE: RefCell<ClientThumbCache> = RefCell::new(ClientThumbCache::default());
}

fn pending_thumb_queue() -> &'static Mutex<VecDeque<PendingThumbCapture>> {
    PENDING_THUMB_CAPTURES.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn thumb_sentinel_path() -> PathBuf {
    PathBuf::from(SLOT_THUMB_SENTINEL)
}

pub fn slot_thumb_tex_id(commit_id: &str) -> String {
    let clean: String = commit_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .map(|c| c.to_ascii_lowercase())
        .take(32)
        .collect();
    format!("rreturn:slot_thumb/{clean}")
}

fn downscale_crop_16x9(src_w: u32, src_h: u32, src_rgba: &[u8], dst_w: u32, dst_h: u32) -> Option<Vec<u8>> {
    let expected = (src_w as usize).checked_mul(src_h as usize)?.checked_mul(4)?;
    if src_w == 0 || src_h == 0 || src_rgba.len() != expected || dst_w == 0 || dst_h == 0 {
        return None;
    }
    let sw = src_w as f64;
    let sh = src_h as f64;
    let target_aspect = dst_w as f64 / dst_h as f64;
    let src_aspect = sw / sh;
    let (crop_x, crop_y, crop_w, crop_h) = if src_aspect > target_aspect {
        let cw = sh * target_aspect;
        ((sw - cw) * 0.5, 0.0, cw, sh)
    } else {
        let ch = sw / target_aspect;
        (0.0, (sh - ch) * 0.5, sw, ch)
    };

    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    for dy in 0..dst_h {
        let sy0 = (crop_y + (dy as f64) * crop_h / dst_h as f64).floor() as usize;
        let sy1 = ((crop_y + ((dy + 1) as f64) * crop_h / dst_h as f64).ceil() as usize)
            .clamp(sy0 + 1, src_h as usize);
        for dx in 0..dst_w {
            let sx0 = (crop_x + (dx as f64) * crop_w / dst_w as f64).floor() as usize;
            let sx1 = ((crop_x + ((dx + 1) as f64) * crop_w / dst_w as f64).ceil() as usize)
                .clamp(sx0 + 1, src_w as usize);
            let mut r_acc = 0u64;
            let mut g_acc = 0u64;
            let mut b_acc = 0u64;
            let mut cnt = 0u64;
            let y_step = ((sy1 - sy0) / 4).max(1);
            let x_step = ((sx1 - sx0) / 4).max(1);
            let mut y = sy0;
            while y < sy1 {
                let row = y * (src_w as usize);
                let mut x = sx0;
                while x < sx1 {
                    let off = (row + x) * 4;
                    r_acc += u64::from(src_rgba[off]);
                    g_acc += u64::from(src_rgba[off + 1]);
                    b_acc += u64::from(src_rgba[off + 2]);
                    cnt += 1;
                    x += x_step;
                }
                y += y_step;
            }
            let cnt = cnt.max(1);
            let dst_off = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
            out[dst_off] = (r_acc / cnt) as u8;
            out[dst_off + 1] = (g_acc / cnt) as u8;
            out[dst_off + 2] = (b_acc / cnt) as u8;
            out[dst_off + 3] = 255;
        }
    }
    Some(out)
}

fn thumb_worker() -> &'static (mpsc::Sender<ThumbWorkerJob>, Mutex<mpsc::Receiver<ThumbWorkerDone>>) {
    THUMB_WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<ThumbWorkerJob>();
        let (done_tx, done_rx) = mpsc::channel::<ThumbWorkerDone>();
        let _ = std::thread::Builder::new()
            .name("rreturn-thumb-worker".to_owned())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        ThumbWorkerJob::EncodeAndSave {
                            world_root,
                            commit_id,
                            src_w,
                            src_h,
                            src_rgba,
                        } => {
                            let Some(rgba) = downscale_crop_16x9(
                                src_w,
                                src_h,
                                &src_rgba,
                                SLOT_THUMB_W,
                                SLOT_THUMB_H,
                            ) else {
                                continue;
                            };
                            if let Some(png_bytes) =
                                rreturn_encode_png_rgba(SLOT_THUMB_W, SLOT_THUMB_H, &rgba)
                            {
                                let dst = rr_vcs::commit_thumb_path(&world_root, &commit_id);
                                if let Some(parent) = dst.parent() {
                                    let _ = fs::create_dir_all(parent);
                                }
                                let tmp = dst.with_extension("png.tmp");
                                if fs::write(&tmp, &png_bytes).is_ok() {
                                    let _ = fs::rename(&tmp, &dst);
                                }
                            }
                            let _ = done_tx.send(ThumbWorkerDone::Ready {
                                commit_id,
                                width: SLOT_THUMB_W,
                                height: SLOT_THUMB_H,
                                rgba,
                            });
                        }
                        ThumbWorkerJob::LoadFromDisk {
                            world_root,
                            commit_id,
                        } => {
                            let path = rr_vcs::commit_thumb_path(&world_root, &commit_id);
                            let loaded = fs::read(&path)
                                .ok()
                                .and_then(|b| rreturn_decode_png_rgba(&b));
                            match loaded {
                                Some((width, height, rgba)) => {
                                    let _ = done_tx.send(ThumbWorkerDone::Ready {
                                        commit_id,
                                        width,
                                        height,
                                        rgba,
                                    });
                                }
                                None => {
                                    let _ = done_tx.send(ThumbWorkerDone::Missing { commit_id });
                                }
                            }
                        }
                    }
                }
            });
        (tx, Mutex::new(done_rx))
    })
}

pub fn enqueue_commit_thumbnail(world_root: PathBuf, commit_id: String, hide_ui: bool) {
    if commit_id.is_empty() {
        return;
    }
    if let Ok(mut q) = pending_thumb_queue().lock() {
        if let Some(existing) = q.iter_mut().find(|e| e.commit_id == commit_id) {
            existing.hide_ui |= hide_ui;
            return;
        }
        while q.len() >= 8 {
            q.pop_front();
        }
        q.push_back(PendingThumbCapture {
            world_root,
            commit_id,
            hide_ui,
        });
    }
}

pub fn thumb_will_hide_settings_overlay() -> bool {
    CLIENT_THUMB_CACHE.with(|cell| {
        cell.borrow()
            .active_capture
            .as_ref()
            .is_some_and(|a| a.hide_ui_frames > 0)
    })
}

pub fn consume_hide_settings_overlay_for_thumb() -> bool {
    CLIENT_THUMB_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(active) = cache.active_capture.as_mut()
            && active.hide_ui_frames > 0
        {
            active.hide_ui_frames -= 1;
            return true;
        }
        false
    })
}

pub fn reset_missing_slot_thumbs() {
    CLIENT_THUMB_CACHE.with(|cell| {
        cell.borrow_mut().missing.clear();
    });
}

pub fn clear_thumb_hide_overlay_failsafe() {
    CLIENT_THUMB_CACHE.with(|cell| {
        if let Some(active) = cell.borrow_mut().active_capture.as_mut() {
            active.hide_ui_frames = 0;
        }
    });
}

fn sync_thumb_world(game: &mut Game<'_>, world_root: &Path) {
    let old_textures: Vec<String> = CLIENT_THUMB_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if cache.active_world.as_deref() == Some(world_root) {
            return Vec::new();
        }
        cache.active_world = Some(world_root.to_path_buf());
        cache.active_capture = None;
        cache.in_flight.clear();
        cache.missing.clear();
        cache.lru.clear();
        cache.uploaded.drain().map(|(_, tid)| tid).collect()
    });
    for tid in old_textures {
        game.rreturn_free_thumb_texture(&tid);
    }
}

fn drain_completed_thumb_uploads(game: &mut Game<'_>) {
    let mut ready_batch = Vec::new();
    let mut missing_batch = Vec::new();
    if let Ok(rx) = thumb_worker().1.lock() {
        while let Ok(item) = rx.try_recv() {
            match item {
                ThumbWorkerDone::Ready {
                    commit_id,
                    width,
                    height,
                    rgba,
                } => ready_batch.push((commit_id, width, height, rgba)),
                ThumbWorkerDone::Missing { commit_id } => missing_batch.push(commit_id),
            }
        }
    }
    if ready_batch.is_empty() && missing_batch.is_empty() {
        return;
    }
    let mut evicted_tex = Vec::new();
    for (commit_id, width, height, rgba) in ready_batch {
        let tex_id = slot_thumb_tex_id(&commit_id);
        let ok = game.rreturn_upload_thumb_texture(&tex_id, width, height, &rgba);
        CLIENT_THUMB_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            cache.in_flight.remove(&commit_id);
            cache.missing.remove(&commit_id);
            if ok {
                cache.uploaded.insert(commit_id.clone(), tex_id);
                cache.lru.retain(|id| id != &commit_id);
                cache.lru.push_back(commit_id);
                while cache.lru.len() > SLOT_THUMB_LRU_CAP {
                    if let Some(old_cid) = cache.lru.pop_front()
                        && let Some(old_tid) = cache.uploaded.remove(&old_cid)
                    {
                        evicted_tex.push(old_tid);
                    }
                }
            }
        });
    }
    for tid in evicted_tex {
        game.rreturn_free_thumb_texture(&tid);
    }
    if !missing_batch.is_empty() {
        CLIENT_THUMB_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            for cid in missing_batch {
                cache.in_flight.remove(&cid);
                if !cache.uploaded.contains_key(&cid) {
                    cache.missing.insert(cid);
                }
            }
        });
    }
}

pub fn poll_thumb_capture_on_frame_pre(game: &mut Game<'_>) {
    if !game.native_window() {
        return;
    }
    let world_root = resolve_ui_world_root(&game.world_root);
    if !world_root.as_os_str().is_empty() {
        sync_thumb_world(game, &world_root);
    }
    drain_completed_thumb_uploads(game);

    // Pick next pending thumbnail capture if none is active.
    let need_submit = CLIENT_THUMB_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(active) = cache.active_capture.as_ref()
            && active.started_at.elapsed() > Duration::from_secs(3)
        {
            cache.active_capture = None;
        }
        if cache.active_capture.is_none()
            && let Ok(mut q) = pending_thumb_queue().lock()
            && let Some(next) = q.pop_front()
        {
            cache.missing.remove(&next.commit_id);
            cache.active_capture = Some(ActiveThumbCapture {
                world_root: next.world_root,
                commit_id: next.commit_id,
                hide_ui: next.hide_ui,
                hide_ui_frames: 0,
                submitted: false,
                started_at: Instant::now(),
            });
        }
        cache
            .active_capture
            .as_ref()
            .is_some_and(|a| !a.submitted)
    });

    if need_submit && game.rreturn_can_queue_thumb() {
        let should_hide = is_world_settings_ui_open(game)
            || CLIENT_THUMB_CACHE.with(|c| {
                c.borrow()
                    .active_capture
                    .as_ref()
                    .is_some_and(|a| a.hide_ui)
            });
        if game.rreturn_queue_thumb_capture(thumb_sentinel_path()) {
            CLIENT_THUMB_CACHE.with(|cell| {
                if let Some(active) = cell.borrow_mut().active_capture.as_mut() {
                    active.submitted = true;
                    active.started_at = Instant::now();
                    active.hide_ui_frames = if should_hide { 1 } else { 0 };
                }
            });
        }
    }
}

pub fn intercept_thumb_screenshot_on_client(game: &mut Game<'_>) {
    let Some((w, h, rgba)) = game.rreturn_take_thumb_capture(&thumb_sentinel_path()) else {
        return;
    };
    let taken = CLIENT_THUMB_CACHE.with(|cell| cell.borrow_mut().active_capture.take());
    if let Some(active) = taken {
        CLIENT_THUMB_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            cache.missing.remove(&active.commit_id);
            cache.in_flight.insert(active.commit_id.clone());
        });
        let _ = thumb_worker().0.send(ThumbWorkerJob::EncodeAndSave {
            world_root: active.world_root,
            commit_id: active.commit_id,
            src_w: w,
            src_h: h,
            src_rgba: rgba,
        });
    }
}

pub fn ensure_slot_thumb_loaded(world_root: &Path, commit_id: &str) -> Option<String> {
    if commit_id.is_empty() {
        return None;
    }
    CLIENT_THUMB_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(tid) = cache.uploaded.get(commit_id).cloned() {
            cache.lru.retain(|id| id != commit_id);
            cache.lru.push_back(commit_id.to_owned());
            return Some(tid);
        }
        if cache.in_flight.contains(commit_id) || cache.missing.contains(commit_id) {
            return None;
        }
        if cache.active_capture.as_ref().is_some_and(|a| a.commit_id == commit_id) {
            return None;
        }
        if world_root.as_os_str().is_empty() {
            return None;
        }
        cache.in_flight.insert(commit_id.to_owned());
        let _ = thumb_worker().0.send(ThumbWorkerJob::LoadFromDisk {
            world_root: world_root.to_path_buf(),
            commit_id: commit_id.to_owned(),
        });
        None
    })
}

pub fn invalidate_slot_thumb(game: &mut Game<'_>, commit_id: &str) {
    let freed = CLIENT_THUMB_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        cache.in_flight.remove(commit_id);
        cache.missing.remove(commit_id);
        cache.lru.retain(|id| id != commit_id);
        cache.uploaded.remove(commit_id)
    });
    if let Some(tid) = freed {
        game.rreturn_free_thumb_texture(&tid);
    }
}
