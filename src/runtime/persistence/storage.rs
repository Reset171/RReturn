use super::types::*;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

pub fn global_settings_path() -> PathBuf {
    Path::new("config").join("rreturn.json")
}

pub fn world_settings_path(world_root: &Path) -> PathBuf {
    world_root.join("rreturn").join("settings.json")
}

pub fn commit_cp_dir(world_root: &Path, commit_id: &str) -> PathBuf {
    rr_vcs::commit_tree_dir(world_root, commit_id)
}

pub fn slot_dir(world_root: &Path, commit_or_ref: &str) -> PathBuf {
    let clean = commit_or_ref.trim();
    if let Ok(cid) = rr_vcs::resolve_commit_id(world_root, clean) {
        return rr_vcs::commit_tree_dir(world_root, &cid);
    }
    rr_vcs::commit_tree_dir(world_root, clean)
}

pub fn has_disk_commit(world_root: &Path, commit_id: &str) -> bool {
    rr_vcs::read_commit(world_root, commit_id).is_some()
}

pub fn ensure_commit_tree_ready(world_root: &Path, commit_id: &str) -> bool {
    if rr_vcs::commit_has_tree(world_root, commit_id) {
        return true;
    }
    let Some(rec) = rr_vcs::read_commit(world_root, commit_id) else {
        return false;
    };
    rr_vcs::materialize_commit_tree(world_root, &rec).is_ok()
}

fn dir_writable(dir: &Path) -> bool {
    if dir.exists() {
        let Ok(meta) = fs::metadata(dir) else {
            return false;
        };
        if !meta.is_dir() || meta.permissions().readonly() {
            return false;
        }
    } else if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".rreturn_wtest_{}", std::process::id()));
    match fs::File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Fast pre-flight writability check before mutating RAM state on commit.
pub fn is_vcs_storage_writable(world_root: &Path) -> bool {
    dir_writable(&rr_vcs::rreturn_dir(world_root))
        && dir_writable(&rr_vcs::commits_dir(world_root))
        && dir_writable(&rr_vcs::objects_dir(world_root))
        && dir_writable(&rr_vcs::refs_heads_dir(world_root))
}

pub fn is_slot_storage_writable(world_root: &Path, _slot: &str) -> bool {
    is_vcs_storage_writable(world_root)
}

pub fn collect_files_recursive(
    dir: &Path,
    map: &mut HashMap<PathBuf, Vec<u8>>,
    target_base: &Path,
    rel_prefix: &Path,
) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            let fname = entry.file_name();
            let next_rel = rel_prefix.join(fname);
            if p.is_dir() {
                collect_files_recursive(&p, map, target_base, &next_rel);
            } else if p.is_file()
                && let Ok(bytes) = fs::read(&p)
            {
                map.insert(target_base.join(&next_rel), bytes);
            }
        }
    }
}

pub fn try_copy_file_preserve_mtime(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::copy(src, dst)?;
    if let (Ok(m), Ok(f)) = (src.metadata(), fs::File::options().write(true).open(dst))
        && let Ok(mtime) = m.modified()
    {
        let _ = f.set_times(std::fs::FileTimes::new().set_modified(mtime));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DiskRestoreReport {
    pub changed: usize,
    pub mca_changed: bool,
}

pub fn restore_disk_files_for_commit_report(
    world_root: &Path,
    commit_id: &str,
    force: bool,
) -> DiskRestoreReport {
    let Some(rec) = rr_vcs::read_commit(world_root, commit_id) else {
        return DiskRestoreReport::default();
    };
    match rr_vcs::restore_commit_world_files(world_root, &rec, force) {
        Ok((changed, mca_changed)) => DiskRestoreReport {
            changed,
            mca_changed,
        },
        Err(_) => DiskRestoreReport::default(),
    }
}

pub fn restore_disk_files_for_slot_report(
    world_root: &Path,
    commit_or_ref: &str,
    force: bool,
) -> DiskRestoreReport {
    let Ok(cid) = rr_vcs::resolve_commit_id(world_root, commit_or_ref) else {
        return DiskRestoreReport::default();
    };
    restore_disk_files_for_commit_report(world_root, &cid, force)
}

pub fn collect_branch_ui_entries(world_root: &Path) -> Vec<rr_vcs::BranchInfo> {
    rr_vcs::list_branches(world_root)
}

pub fn collect_slot_ui_entries(world_root: &Path, _active_slot: &str) -> Vec<SlotUiEntry> {
    collect_branch_ui_entries(world_root)
        .into_iter()
        .map(|b| SlotUiEntry {
            name: b.name,
            exists: b.tip_commit.is_some(),
            game_time: b.game_time,
            saved_at_unix: b.saved_at_unix,
            guests_count: b.guests_count,
            is_active: b.is_active,
        })
        .collect()
}

pub fn format_uuid_std(u: u128) -> String {
    let hex = format!("{:032x}", u);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}
