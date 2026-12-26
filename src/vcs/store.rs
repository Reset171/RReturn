use super::is_valid_branch_name;
use super::objects::{
    atomic_write_file, branch_ref_path, commit_dir, commit_meta_path, commit_thumb_path,
    commit_tree_dir, commits_dir, head_file_path, refs_heads_dir, sha256_bytes,
    write_commit_tree_files,
};
use super::short_commit_id;
use super::types::{
    AUTOSAVE_BRANCH, BranchInfo, BranchRef, CommitKind, CommitLogEntry, CommitRecord,
    DEFAULT_MAIN_BRANCH, HeadState, ResolvedRevision,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static COMMIT_NONCE: AtomicU64 = AtomicU64::new(1);

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn read_head(world_root: &Path) -> HeadState {
    let p = head_file_path(world_root);
    if let Ok(text) = fs::read_to_string(&p)
        && let Ok(head) = serde_json::from_str::<HeadState>(&text)
    {
        return head;
    }
    HeadState::default()
}

pub fn write_head(world_root: &Path, head: &HeadState) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(head).map_err(io::Error::other)?;
    atomic_write_file(&head_file_path(world_root), &bytes)
}

pub fn read_branch_ref(world_root: &Path, branch: &str) -> Option<BranchRef> {
    if !is_valid_branch_name(branch) {
        return None;
    }
    let text = fs::read_to_string(branch_ref_path(world_root, branch)).ok()?;
    serde_json::from_str::<BranchRef>(&text).ok()
}

pub fn write_branch_ref(world_root: &Path, branch: &str, r: &BranchRef) -> io::Result<()> {
    if !is_valid_branch_name(branch) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid branch name"));
    }
    let bytes = serde_json::to_vec_pretty(r).map_err(io::Error::other)?;
    atomic_write_file(&branch_ref_path(world_root, branch), &bytes)
}

pub fn branch_exists(world_root: &Path, branch: &str) -> bool {
    if !is_valid_branch_name(branch) {
        return false;
    }
    if branch_ref_path(world_root, branch).is_file() {
        return true;
    }
    matches!(read_head(world_root), HeadState::Branch { branch: ref b } if b == branch)
}

pub fn read_commit(world_root: &Path, id: &str) -> Option<CommitRecord> {
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
        return None;
    }
    let text = fs::read_to_string(commit_meta_path(world_root, id)).ok()?;
    serde_json::from_str::<CommitRecord>(&text).ok()
}

pub fn commit_has_tree(world_root: &Path, id: &str) -> bool {
    commit_tree_dir(world_root, id).join("checkpoint.rrsn").is_file()
}

pub fn write_commit_meta(world_root: &Path, record: &CommitRecord) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(record).map_err(io::Error::other)?;
    atomic_write_file(&commit_meta_path(world_root, &record.id), &bytes)
}

pub fn resolve_head_commit(world_root: &Path) -> Option<String> {
    match read_head(world_root) {
        HeadState::Branch { branch } => read_branch_ref(world_root, &branch).and_then(|r| r.commit),
        HeadState::Detached { commit } => (!commit.is_empty()).then_some(commit),
        HeadState::None => None,
    }
}

fn generate_commit_id(
    parent: Option<&str>,
    message: &str,
    kind: CommitKind,
    game_time: i64,
    saved_at_unix: u64,
    blobs: &BTreeMap<String, String>,
) -> String {
    let nonce = COMMIT_NONCE.fetch_add(1, Ordering::Relaxed);
    let subsec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut payload = format!(
        "parent={};kind={};gt={};ts={};subsec={};nonce={};msg={}\n",
        parent.unwrap_or("none"),
        kind.as_str(),
        game_time,
        saved_at_unix,
        subsec,
        nonce,
        message
    );
    for (k, v) in blobs {
        payload.push_str(k);
        payload.push('=');
        payload.push_str(v);
        payload.push('\n');
    }
    let digest = sha256_bytes(payload.as_bytes());
    digest[..16].to_owned()
}

#[allow(clippy::too_many_arguments)]
pub fn prepare_new_commit_target(
    world_root: &Path,
    explicit_branch: Option<&str>,
    kind: CommitKind,
    message: String,
    game_time: i64,
    day_time: i64,
    saved_at_unix: u64,
    guests_count: u32,
    dim: &str,
    blobs: BTreeMap<String, String>,
) -> io::Result<(CommitRecord, HeadState)> {
    let head = read_head(world_root);
    let (target_branch, parent, next_head) = if let Some(br) = explicit_branch {
        if !is_valid_branch_name(br) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid branch name"));
        }
        let parent = read_branch_ref(world_root, br).and_then(|r| r.commit);
        (Some(br.to_owned()), parent, head.clone())
    } else {
        match head {
            HeadState::Branch { branch } => {
                let parent = read_branch_ref(world_root, &branch).and_then(|r| r.commit);
                (
                    Some(branch.clone()),
                    parent,
                    HeadState::Branch { branch },
                )
            }
            HeadState::Detached { commit } => {
                let parent = read_commit(world_root, &commit).map(|_| commit);
                // Temporary placeholder; updated with new commit id below.
                (None, parent, HeadState::Detached { commit: String::new() })
            }
            HeadState::None => (
                Some(DEFAULT_MAIN_BRANCH.to_owned()),
                None,
                HeadState::Branch {
                    branch: DEFAULT_MAIN_BRANCH.to_owned(),
                },
            ),
        }
    };

    let msg = message.trim().to_owned();
    let id = generate_commit_id(
        parent.as_deref(),
        &msg,
        kind,
        game_time,
        saved_at_unix,
        &blobs,
    );
    let final_head = match next_head {
        HeadState::Detached { .. } => HeadState::Detached { commit: id.clone() },
        other => other,
    };
    let rec = CommitRecord {
        id: id.clone(),
        parent,
        message: msg,
        kind,
        game_time,
        day_time,
        saved_at_unix,
        guests_count,
        dim: dim.to_owned(),
        blobs,
    };
    write_commit_meta(world_root, &rec)?;
    if let Some(ref b) = target_branch {
        write_branch_ref(
            world_root,
            b,
            &BranchRef {
                commit: Some(id),
                updated_at_unix: saved_at_unix,
            },
        )?;
    }
    if explicit_branch.is_none() || final_head != read_head(world_root) {
        write_head(world_root, &final_head)?;
    }
    Ok((rec, final_head))
}

pub fn finalize_commit_record(
    world_root: &Path,
    mut record: CommitRecord,
    materialize_tree: bool,
) -> io::Result<CommitRecord> {
    if materialize_tree {
        write_commit_tree_files(world_root, &record.id, &record.blobs)?;
    }
    if let Some(latest) = read_commit(world_root, &record.id) {
        record.parent = latest.parent;
    }
    write_commit_meta(world_root, &record)?;
    Ok(record)
}

pub fn delete_commit_if_unreferenced(world_root: &Path, id: &str) {
    let dir = commit_dir(world_root, id);
    if dir.exists() {
        let _ = fs::remove_dir_all(dir);
    }
}

fn step_ancestors(world_root: &Path, start: &str, steps: usize) -> Result<String, String> {
    let mut cur = start.to_owned();
    for _ in 0..steps {
        let rec = read_commit(world_root, &cur)
            .ok_or_else(|| format!("Commit '{cur}' not found while walking history."))?;
        cur = rec
            .parent
            .ok_or_else(|| format!("Commit '{}' has no parent.", short_commit_id(&cur)))?;
    }
    Ok(cur)
}

fn find_commit_by_prefix(world_root: &Path, prefix: &str) -> Result<Option<String>, String> {
    let low = prefix.to_ascii_lowercase();
    if low.len() < 4 || !low.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    if commit_meta_path(world_root, &low).is_file() {
        return Ok(Some(low));
    }
    let mut matches = Vec::new();
    if let Ok(entries) = fs::read_dir(commits_dir(world_root)) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with(&low) && e.path().join("commit.json").is_file() {
                matches.push(name);
            }
        }
    }
    match matches.len() {
        0 => Ok(None),
        1 => Ok(Some(matches.remove(0))),
        _ => Err(format!("Ambiguous commit prefix '{prefix}'.")),
    }
}

pub fn resolve_revision(world_root: &Path, spec: &str) -> Result<ResolvedRevision, String> {
    let mut s = spec.trim();
    if s.is_empty() {
        return Err("Empty revision.".to_owned());
    }
    let mut back_steps = 0usize;
    loop {
        if let Some(stripped) = s.strip_suffix('^') {
            back_steps += 1;
            s = stripped;
            continue;
        }
        if let Some(idx) = s.rfind('~') {
            let n_str = &s[idx + 1..];
            if !n_str.is_empty() && n_str.bytes().all(|b| b.is_ascii_digit()) {
                let n: usize = n_str.parse().map_err(|_| format!("Invalid offset '~{n_str}'"))?;
                back_steps += n;
                s = &s[..idx];
                continue;
            }
        }
        break;
    }

    if s == "HEAD" {
        let head_cid = resolve_head_commit(world_root)
            .ok_or_else(|| "HEAD does not point to any commit yet.".to_owned())?;
        let cid = step_ancestors(world_root, &head_cid, back_steps)?;
        return Ok(ResolvedRevision::Commit { commit: cid });
    }

    if back_steps == 0
        && is_valid_branch_name(s)
        && branch_exists(world_root, s)
    {
        let commit = read_branch_ref(world_root, s).and_then(|r| r.commit);
        return Ok(ResolvedRevision::Branch {
            name: s.to_owned(),
            commit,
        });
    }

    if is_valid_branch_name(s)
        && let Some(br) = read_branch_ref(world_root, s)
    {
        let tip = br
            .commit
            .ok_or_else(|| format!("Branch '{s}' has no commits yet."))?;
        let cid = step_ancestors(world_root, &tip, back_steps)?;
        return Ok(ResolvedRevision::Commit { commit: cid });
    }

    if let Some(cid) = find_commit_by_prefix(world_root, s)? {
        let resolved = step_ancestors(world_root, &cid, back_steps)?;
        return Ok(ResolvedRevision::Commit { commit: resolved });
    }

    Err(format!("Unknown branch or commit '{spec}'."))
}

pub fn resolve_commit_id(world_root: &Path, spec: &str) -> Result<String, String> {
    match resolve_revision(world_root, spec)? {
        ResolvedRevision::Commit { commit } => Ok(commit),
        ResolvedRevision::Branch { name, commit } => commit
            .ok_or_else(|| format!("Branch '{name}' has no commits yet.")),
    }
}

pub fn create_branch(
    world_root: &Path,
    name: &str,
    start_rev: Option<&str>,
    switch_to: bool,
    force: bool,
) -> Result<Option<String>, String> {
    let clean = name.trim();
    if !is_valid_branch_name(clean) {
        return Err("Invalid branch name: use 1-32 characters of [A-Za-z0-9_-].".to_owned());
    }
    if branch_exists(world_root, clean) && !force {
        return Err(format!("Branch '{clean}' already exists."));
    }
    let start_commit = match start_rev {
        Some(rev) => Some(resolve_commit_id(world_root, rev)?),
        None => resolve_head_commit(world_root),
    };
    write_branch_ref(
        world_root,
        clean,
        &BranchRef {
            commit: start_commit.clone(),
            updated_at_unix: now_unix(),
        },
    )
    .map_err(|e| format!("Failed to create branch '{clean}': {e}"))?;
    if switch_to {
        write_head(
            world_root,
            &HeadState::Branch {
                branch: clean.to_owned(),
            },
        )
        .map_err(|e| format!("Failed to update HEAD: {e}"))?;
    }
    Ok(start_commit)
}

pub fn switch_branch(world_root: &Path, name: &str) -> Result<Option<String>, String> {
    let clean = name.trim();
    if !is_valid_branch_name(clean) {
        return Err("Invalid branch name: use 1-32 characters of [A-Za-z0-9_-].".to_owned());
    }
    if !branch_exists(world_root, clean) {
        return Err(format!("Branch '{clean}' not found."));
    }
    let commit = read_branch_ref(world_root, clean).and_then(|r| r.commit);
    if branch_ref_path(world_root, clean).is_file() {
        let _ = write_head(
            world_root,
            &HeadState::Branch {
                branch: clean.to_owned(),
            },
        );
    } else {
        write_branch_ref(
            world_root,
            clean,
            &BranchRef {
                commit: None,
                updated_at_unix: now_unix(),
            },
        )
        .map_err(|e| format!("Failed to initialize branch '{clean}': {e}"))?;
        write_head(
            world_root,
            &HeadState::Branch {
                branch: clean.to_owned(),
            },
        )
        .map_err(|e| format!("Failed to update HEAD: {e}"))?;
    }
    Ok(commit)
}

pub fn attach_branch_no_checkout(world_root: &Path, name: &str) -> Result<Option<String>, String> {
    let clean = name.trim();
    if !is_valid_branch_name(clean) {
        return Err("Invalid branch name: use 1-32 characters of [A-Za-z0-9_-].".to_owned());
    }
    if !branch_exists(world_root, clean) {
        return create_branch(world_root, clean, None, true, false);
    }
    switch_branch(world_root, clean)
}

pub fn checkout_revision(
    world_root: &Path,
    spec: &str,
    prefer_branch: Option<&str>,
) -> Result<(HeadState, String), String> {
    match resolve_revision(world_root, spec)? {
        ResolvedRevision::Branch { name, commit } => {
            let cid = commit.ok_or_else(|| format!("Branch '{name}' has no commits yet."))?;
            let head = HeadState::Branch { branch: name };
            write_head(world_root, &head).map_err(|e| format!("Failed to update HEAD: {e}"))?;
            Ok((head, cid))
        }
        ResolvedRevision::Commit { commit } => {
            let attach = prefer_branch.and_then(|b| {
                read_branch_ref(world_root, b)
                    .and_then(|r| r.commit)
                    .filter(|tip| tip == &commit)
                    .map(|_| b.to_owned())
            });
            let head = match attach {
                Some(b) => HeadState::Branch { branch: b },
                None => HeadState::Detached {
                    commit: commit.clone(),
                },
            };
            write_head(world_root, &head).map_err(|e| format!("Failed to update HEAD: {e}"))?;
            Ok((head, commit))
        }
    }
}

pub fn rename_branch(
    world_root: &Path,
    old_name: &str,
    new_name: &str,
    force: bool,
) -> Result<(), String> {
    let old_c = old_name.trim();
    let new_c = new_name.trim();
    if !is_valid_branch_name(old_c) || !is_valid_branch_name(new_c) {
        return Err("Invalid branch name: use 1-32 characters of [A-Za-z0-9_-].".to_owned());
    }
    if old_c == new_c {
        return Ok(());
    }
    if !branch_exists(world_root, old_c) {
        return Err(format!("Branch '{old_c}' not found."));
    }
    if branch_exists(world_root, new_c) && !force {
        return Err(format!("Branch '{new_c}' already exists."));
    }
    let old_path = branch_ref_path(world_root, old_c);
    if old_path.is_file() {
        let mut r = read_branch_ref(world_root, old_c).unwrap_or(BranchRef {
            commit: None,
            updated_at_unix: now_unix(),
        });
        r.updated_at_unix = now_unix();
        write_branch_ref(world_root, new_c, &r).map_err(|e| format!("Rename failed: {e}"))?;
        let _ = fs::remove_file(&old_path);
    } else {
        write_branch_ref(
            world_root,
            new_c,
            &BranchRef {
                commit: None,
                updated_at_unix: now_unix(),
            },
        )
        .map_err(|e| format!("Rename failed: {e}"))?;
    }
    if let HeadState::Branch { branch } = read_head(world_root)
        && branch == old_c
    {
        write_head(
            world_root,
            &HeadState::Branch {
                branch: new_c.to_owned(),
            },
        )
        .map_err(|e| format!("Failed to update HEAD: {e}"))?;
    }
    Ok(())
}

pub fn delete_branch(world_root: &Path, name: &str) -> Result<HeadState, String> {
    let clean = name.trim();
    if !is_valid_branch_name(clean) {
        return Err("Invalid branch name: use 1-32 characters of [A-Za-z0-9_-].".to_owned());
    }
    if !branch_exists(world_root, clean) {
        return Err(format!("Branch '{clean}' not found."));
    }
    let ref_path = branch_ref_path(world_root, clean);
    if ref_path.is_file() {
        fs::remove_file(&ref_path).map_err(|e| format!("Failed to delete branch '{clean}': {e}"))?;
    }
    let mut cur_head = read_head(world_root);
    if matches!(&cur_head, HeadState::Branch { branch } if branch == clean) {
        let next = list_branches_raw(world_root)
            .into_iter()
            .find(|(b, _)| b != clean && b != AUTOSAVE_BRANCH)
            .map(|(b, _)| b);
        cur_head = match next {
            Some(b) => HeadState::Branch { branch: b },
            None => HeadState::None,
        };
        write_head(world_root, &cur_head).map_err(|e| format!("Failed to update HEAD: {e}"))?;
    }
    Ok(cur_head)
}

pub fn delete_commit(
    world_root: &Path,
    commit_spec: &str,
) -> Result<(HeadState, Option<String>), String> {
    let target_id = resolve_commit_id(world_root, commit_spec)?;
    let deleted = read_commit(world_root, &target_id)
        .ok_or_else(|| format!("Commit '{target_id}' not found."))?;
    let fallback_parent = deleted.parent.clone();

    // Splice DAG: re-parent any child commit pointing to target_id.
    if let Ok(entries) = fs::read_dir(commits_dir(world_root)) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == target_id {
                continue;
            }
            if let Some(mut child) = read_commit(world_root, &name)
                && child.parent.as_deref() == Some(target_id.as_str())
            {
                child.parent = fallback_parent.clone();
                let _ = write_commit_meta(world_root, &child);
            }
        }
    }

    // Rewind any branch pointing to the deleted commit back to its parent.
    for (bname, mut bref) in list_branches_raw(world_root) {
        if bref.commit.as_deref() == Some(target_id.as_str()) {
            bref.commit = fallback_parent.clone();
            bref.updated_at_unix = now_unix();
            let _ = write_branch_ref(world_root, &bname, &bref);
        }
    }

    let mut head = read_head(world_root);
    if matches!(&head, HeadState::Detached { commit } if commit == &target_id) {
        head = match &fallback_parent {
            Some(p) => HeadState::Detached { commit: p.clone() },
            None => HeadState::None,
        };
        let _ = write_head(world_root, &head);
    }

    let _ = fs::remove_dir_all(commit_dir(world_root, &target_id));
    Ok((head, fallback_parent))
}

pub fn reset_branch(
    world_root: &Path,
    branch_opt: Option<&str>,
    target_spec: &str,
) -> Result<String, String> {
    let target_id = resolve_commit_id(world_root, target_spec)?;
    let branch_name = match branch_opt {
        Some(b) => b.trim().to_owned(),
        None => match read_head(world_root) {
            HeadState::Branch { branch } => branch,
            HeadState::Detached { .. } | HeadState::None => {
                return Err("HEAD is not attached to a branch.".to_owned());
            }
        },
    };
    if !is_valid_branch_name(&branch_name) {
        return Err("Invalid branch name: use 1-32 characters of [A-Za-z0-9_-].".to_owned());
    }
    write_branch_ref(
        world_root,
        &branch_name,
        &BranchRef {
            commit: Some(target_id.clone()),
            updated_at_unix: now_unix(),
        },
    )
    .map_err(|e| format!("Failed to reset branch '{branch_name}': {e}"))?;
    Ok(target_id)
}

pub fn trim_branch_history(world_root: &Path, branch: &str, max_commits: usize) -> usize {
    if max_commits == 0 {
        return 0;
    }
    let Some(tip) = read_branch_ref(world_root, branch).and_then(|r| r.commit) else {
        return 0;
    };
    let mut cur_id = Some(tip);
    let mut depth = 0usize;
    let mut trimmed = 0usize;
    let mut seen = HashSet::new();
    while let Some(cid) = cur_id {
        if !seen.insert(cid.clone()) {
            break;
        }
        depth += 1;
        let Some(mut rec) = read_commit(world_root, &cid) else {
            break;
        };
        let next = rec.parent.clone();
        if depth == max_commits {
            if rec.parent.is_some() {
                rec.parent = None;
                if write_commit_meta(world_root, &rec).is_ok() {
                    let mut c = next;
                    while let Some(tail_id) = c {
                        if !seen.insert(tail_id.clone()) {
                            break;
                        }
                        trimmed += 1;
                        c = read_commit(world_root, &tail_id).and_then(|r| r.parent);
                    }
                }
            }
            break;
        }
        cur_id = next;
    }
    trimmed
}

fn list_branches_raw(world_root: &Path) -> Vec<(String, BranchRef)> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(refs_heads_dir(world_root)) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("ref") {
                continue;
            }
            let Some(stem) = p.file_stem().and_then(|x| x.to_str()) else {
                continue;
            };
            if !is_valid_branch_name(stem) {
                continue;
            }
            if let Ok(txt) = fs::read_to_string(&p)
                && let Ok(bref) = serde_json::from_str::<BranchRef>(&txt)
            {
                out.push((stem.to_owned(), bref));
            }
        }
    }
    out
}

fn count_branch_commits(world_root: &Path, tip: Option<&str>) -> usize {
    let mut count = 0usize;
    let mut cur = tip.map(ToOwned::to_owned);
    let mut seen = HashSet::new();
    while let Some(cid) = cur {
        if !seen.insert(cid.clone()) {
            break;
        }
        count += 1;
        cur = read_commit(world_root, &cid).and_then(|r| r.parent);
    }
    count
}

pub fn list_branches(world_root: &Path) -> Vec<BranchInfo> {
    let head = read_head(world_root);
    let active_branch = match &head {
        HeadState::Branch { branch } => Some(branch.clone()),
        _ => None,
    };
    let mut raw = list_branches_raw(world_root);
    if let Some(ref ab) = active_branch
        && !raw.iter().any(|(n, _)| n == ab)
    {
        raw.push((
            ab.clone(),
            BranchRef {
                commit: None,
                updated_at_unix: 0,
            },
        ));
    }

    let mut out = Vec::with_capacity(raw.len());
    for (name, bref) in raw {
        let tip_rec = bref.commit.as_deref().and_then(|id| read_commit(world_root, id));
        let commit_count = count_branch_commits(world_root, bref.commit.as_deref());
        let (game_time, saved_at_unix, guests_count, last_message, last_kind) = match tip_rec {
            Some(c) => (
                c.game_time,
                c.saved_at_unix,
                c.guests_count,
                c.message,
                Some(c.kind),
            ),
            None => (0, bref.updated_at_unix, 0, String::new(), None),
        };
        let is_active = active_branch.as_deref() == Some(name.as_str());
        let is_autosave = name == AUTOSAVE_BRANCH;
        out.push(BranchInfo {
            name,
            tip_commit: bref.commit,
            commit_count,
            game_time,
            saved_at_unix,
            guests_count,
            last_message,
            last_kind,
            is_active,
            is_autosave,
        });
    }

    out.sort_by(|a, b| {
        b.is_active
            .cmp(&a.is_active)
            .then_with(|| a.is_autosave.cmp(&b.is_autosave))
            .then_with(|| b.saved_at_unix.cmp(&a.saved_at_unix))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

pub fn log_commits(
    world_root: &Path,
    rev_spec: Option<&str>,
    limit: usize,
) -> Vec<CommitLogEntry> {
    let start_commit = match rev_spec {
        Some(spec) => resolve_commit_id(world_root, spec).ok(),
        None => resolve_head_commit(world_root),
    };
    let Some(start) = start_commit else {
        return Vec::new();
    };
    let head_commit = resolve_head_commit(world_root);
    let mut tips_map: HashMap<String, Vec<String>> = HashMap::new();
    for (bname, bref) in list_branches_raw(world_root) {
        if let Some(cid) = bref.commit {
            tips_map.entry(cid).or_default().push(bname);
        }
    }
    for v in tips_map.values_mut() {
        v.sort();
    }

    let max = if limit == 0 { usize::MAX } else { limit };
    let mut out = Vec::new();
    let mut cur = Some(start);
    let mut seen = HashSet::new();
    while let Some(cid) = cur {
        if out.len() >= max || !seen.insert(cid.clone()) {
            break;
        }
        let Some(rec) = read_commit(world_root, &cid) else {
            break;
        };
        let next = rec.parent.clone();
        let branches_here = tips_map.get(&rec.id).cloned().unwrap_or_default();
        let is_head = head_commit.as_deref() == Some(rec.id.as_str());
        let short_id = short_commit_id(&rec.id).to_owned();
        let is_autosave = rec.kind == CommitKind::Autosave
            || (rev_spec == Some(AUTOSAVE_BRANCH) && rec.kind != CommitKind::Manual && rec.kind != CommitKind::Hotkey);
        let has_thumb = commit_thumb_path(world_root, &rec.id).is_file();
        out.push(CommitLogEntry {
            id: rec.id,
            short_id,
            parent: rec.parent,
            message: rec.message,
            kind: rec.kind,
            game_time: rec.game_time,
            saved_at_unix: rec.saved_at_unix,
            guests_count: rec.guests_count,
            dim: rec.dim,
            is_head,
            is_autosave,
            has_thumb,
            branches_here,
        });
        cur = next;
    }
    out
}

pub fn list_all_commits(world_root: &Path, limit: usize) -> Vec<CommitLogEntry> {
    let head = read_head(world_root);
    let head_commit = resolve_head_commit(world_root);
    let branches = list_branches_raw(world_root);

    let mut tips_map: HashMap<String, Vec<String>> = HashMap::new();
    for (bname, bref) in &branches {
        if let Some(cid) = &bref.commit {
            tips_map.entry(cid.clone()).or_default().push(bname.clone());
        }
    }
    for v in tips_map.values_mut() {
        v.sort();
    }

    let mut records: HashMap<String, CommitRecord> = HashMap::new();
    let mut on_regular: HashSet<String> = HashSet::new();
    let mut on_autosave: HashSet<String> = HashSet::new();

    let mut walk = |start: Option<String>, is_auto_branch: bool| {
        let mut cur = start;
        let mut visited = HashSet::new();
        while let Some(cid) = cur {
            if !visited.insert(cid.clone()) {
                break;
            }
            let next = if let Some(existing) = records.get(&cid) {
                existing.parent.clone()
            } else if let Some(rec) = read_commit(world_root, &cid) {
                let p = rec.parent.clone();
                records.insert(cid.clone(), rec);
                p
            } else {
                break;
            };
            if is_auto_branch {
                on_autosave.insert(cid);
            } else {
                on_regular.insert(cid);
            }
            cur = next;
        }
    };

    for (bname, bref) in &branches {
        walk(bref.commit.clone(), bname == AUTOSAVE_BRANCH);
    }
    if let HeadState::Detached { commit } = &head {
        walk(Some(commit.clone()), false);
    }

    let mut out: Vec<CommitLogEntry> = records
        .into_values()
        .map(|rec| {
            let branches_here = tips_map.get(&rec.id).cloned().unwrap_or_default();
            let is_head = head_commit.as_deref() == Some(rec.id.as_str());
            let short_id = short_commit_id(&rec.id).to_owned();
            let is_autosave = rec.kind == CommitKind::Autosave
                || (on_autosave.contains(&rec.id) && !on_regular.contains(&rec.id));
            let has_thumb = commit_thumb_path(world_root, &rec.id).is_file();
            CommitLogEntry {
                id: rec.id,
                short_id,
                parent: rec.parent,
                message: rec.message,
                kind: rec.kind,
                game_time: rec.game_time,
                saved_at_unix: rec.saved_at_unix,
                guests_count: rec.guests_count,
                dim: rec.dim,
                is_head,
                is_autosave,
                has_thumb,
                branches_here,
            }
        })
        .collect();

    out.sort_by(|a, b| {
        b.saved_at_unix
            .cmp(&a.saved_at_unix)
            .then_with(|| b.game_time.cmp(&a.game_time))
            .then_with(|| a.id.cmp(&b.id))
    });
    if limit > 0 && out.len() > limit {
        out.truncate(limit);
    }
    out
}

pub fn rename_commit_message(
    world_root: &Path,
    commit_spec: &str,
    new_message: &str,
) -> Result<CommitRecord, String> {
    let target_id = resolve_commit_id(world_root, commit_spec)?;
    let mut rec = read_commit(world_root, &target_id)
        .ok_or_else(|| format!("Commit '{target_id}' not found."))?;
    let clean: String = new_message
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    rec.message = clean;
    write_commit_meta(world_root, &rec)
        .map_err(|e| format!("Failed to update commit metadata: {e}"))?;
    Ok(rec)
}
