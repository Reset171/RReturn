use super::super::Game;
use super::api_bridge::api_on_slot_deleted;
use super::disk_persist::{
    clear_slot_disk_region_files, discard_or_wait_commit_disk_persist, enqueue_bg_vcs_gc,
    flush_and_wait_disk_persists,
};
use super::policy::{has_level_4_permission, tr};
use super::restore::{checkout_and_rollback_on_server, rollback_commit_on_server_opts};
use super::snapshots::{delete_client_slot_snapshot, delete_commit_snapshot};
use super::types::{with_state, with_state_mut};
use std::path::Path;

pub fn sync_head_state_from_disk(world_root: &Path) {
    let head = rr_vcs::read_head(world_root);
    let cid = rr_vcs::resolve_head_commit(world_root);
    let has_auto = rr_vcs::resolve_commit_id(world_root, rr_vcs::AUTOSAVE_BRANCH).is_ok();
    with_state_mut(|st| {
        st.sync_head(head, cid);
        st.has_autosave = has_auto;
    });
}

pub fn delete_branch_on_server(game: &mut Game<'_>, branch: &str) -> bool {
    let name = branch.trim();
    if name.is_empty() || !rr_vcs::is_valid_branch_name(name) {
        return false;
    }
    if rr_vcs::delete_branch(&game.world_root, name).is_err() {
        return false;
    }
    sync_head_state_from_disk(&game.world_root);
    enqueue_bg_vcs_gc(&game.world_root);
    api_on_slot_deleted(name);
    true
}

pub fn delete_slot_on_server(game: &mut Game<'_>, slot: &str) -> bool {
    delete_branch_on_server(game, slot)
}

pub fn delete_commit_on_server(game: &mut Game<'_>, rev: &str) -> Result<String, String> {
    let clean = rev.trim();
    if clean.is_empty() {
        return Err("Empty commit reference.".to_owned());
    }
    let cid = rr_vcs::resolve_commit_id(&game.world_root, clean)?;
    discard_or_wait_commit_disk_persist(&cid);
    clear_slot_disk_region_files(&cid);
    delete_commit_snapshot(&cid);
    delete_client_slot_snapshot(&cid);
    rr_vcs::delete_commit(&game.world_root, &cid)?;
    sync_head_state_from_disk(&game.world_root);
    enqueue_bg_vcs_gc(&game.world_root);
    Ok(cid)
}

pub fn handle_branch_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    let sub = args.first().copied().unwrap_or("list");
    match sub {
        "list" => {
            flush_and_wait_disk_persists(game);
            let branches = rr_vcs::list_branches(&game.world_root);
            let (head_state, head_commit) =
                with_state(|st| (st.head_state.clone(), st.head_commit.clone()));
            let list: Vec<serde_json::Value> = branches
                .iter()
                .map(|b| {
                    serde_json::json!({
                        "name": b.name,
                        "tip_commit": b.tip_commit,
                        "commit_count": b.commit_count,
                        "is_active": b.is_active,
                        "is_autosave": b.is_autosave,
                        "last_message": b.last_message,
                        "last_kind": b.last_kind.map(rr_vcs::CommitKind::as_str),
                        "saved_at_unix": b.saved_at_unix,
                        "game_time": b.game_time,
                    })
                })
                .collect();
            serde_json::to_string_pretty(&serde_json::json!({
                "head_state": match &head_state {
                    rr_vcs::HeadState::Branch { .. } => "branch",
                    rr_vcs::HeadState::Detached { .. } => "detached",
                    rr_vcs::HeadState::None => "none",
                },
                "current_branch": head_state.branch_name(),
                "head_commit": head_commit,
                "detached_commit": head_state.detached_commit(),
                "branches": list,
            }))
            .unwrap_or_else(|_| "{}".to_owned())
        }
        "create" | "new" => {
            let name = args.get(1).copied().unwrap_or("").trim();
            let start = args.get(2).copied().map(str::trim).filter(|s| !s.is_empty());
            match rr_vcs::create_branch(&game.world_root, name, start, false, false) {
                Ok(_) => {
                    sync_head_state_from_disk(&game.world_root);
                    format!("[RReturn] Created branch '{}'.", name)
                }
                Err(e) => format!("[RReturn] {e}"),
            }
        }
        "switch" | "attach" => {
            let name = args.get(1).copied().unwrap_or("").trim();
            match rr_vcs::attach_branch_no_checkout(&game.world_root, name) {
                Ok(_) => {
                    sync_head_state_from_disk(&game.world_root);
                    format!("[RReturn] HEAD attached to branch '{}'.", name)
                }
                Err(e) => format!("[RReturn] {e}"),
            }
        }
        "rename" | "mv" => {
            let old_name = args.get(1).copied().unwrap_or("").trim();
            let new_name = args.get(2).copied().unwrap_or("").trim();
            match rr_vcs::rename_branch(&game.world_root, old_name, new_name, false) {
                Ok(()) => {
                    sync_head_state_from_disk(&game.world_root);
                    format!("[RReturn] Renamed branch '{}' -> '{}'.", old_name, new_name)
                }
                Err(e) => format!("[RReturn] {e}"),
            }
        }
        "delete" | "rm" => {
            if !has_level_4_permission(game, requester) {
                return tr("command.rreturn.no_permission");
            }
            let name = args.get(1).copied().unwrap_or("").trim();
            if delete_branch_on_server(game, name) {
                format!("[RReturn] Deleted branch '{}'.", name)
            } else {
                format!("[RReturn] Branch '{}' not found or invalid name.", name)
            }
        }
        _ => "[RReturn] Usage: /rreturn branch <list|create|switch|rename|delete> [args]"
            .to_owned(),
    }
}

pub fn handle_switch_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    let first = args.first().copied().unwrap_or("");
    if first == "-c" || first == "--create" {
        let name = args.get(1).copied().unwrap_or("").trim();
        let start = args.get(2).copied().map(str::trim).filter(|s| !s.is_empty());
        if start.is_some() && !has_level_4_permission(game, requester) {
            return tr("command.rreturn.no_permission");
        }
        return match rr_vcs::create_branch(&game.world_root, name, start, true, false) {
            Ok(_) => {
                sync_head_state_from_disk(&game.world_root);
                if let Some(rev) = start {
                    let _ = checkout_and_rollback_on_server(game, rev, Some(name), true);
                }
                format!("[RReturn] Switched to new branch '{}'.", name)
            }
            Err(e) => format!("[RReturn] {e}"),
        };
    }
    if !has_level_4_permission(game, requester) {
        return tr("command.rreturn.no_permission");
    }
    let name = first.trim();
    if name.is_empty() || !rr_vcs::branch_exists(&game.world_root, name) {
        return format!("[RReturn] Branch '{}' not found.", name);
    }
    match checkout_and_rollback_on_server(game, name, Some(name), true) {
        Ok((_, cid)) => format!(
            "[RReturn] Switched to branch '{}' (#{}).",
            name,
            rr_vcs::short_commit_id(&cid)
        ),
        Err(e) => format!("[RReturn] {e}"),
    }
}

pub fn handle_checkout_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    if !has_level_4_permission(game, requester) {
        return tr("command.rreturn.no_permission");
    }
    let rev = args.first().copied().unwrap_or("HEAD").trim();
    match checkout_and_rollback_on_server(game, rev, None, true) {
        Ok((head, cid)) => match head {
            rr_vcs::HeadState::Branch { branch } => format!(
                "[RReturn] Checked out branch '{}' (#{}).",
                branch,
                rr_vcs::short_commit_id(&cid)
            ),
            rr_vcs::HeadState::Detached { .. } => format!(
                "[RReturn] Detached HEAD at #{}.",
                rr_vcs::short_commit_id(&cid)
            ),
            rr_vcs::HeadState::None => format!(
                "[RReturn] Loaded #{}.",
                rr_vcs::short_commit_id(&cid)
            ),
        },
        Err(e) => format!("[RReturn] {e}"),
    }
}

pub fn handle_reset_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    if !has_level_4_permission(game, requester) {
        return tr("command.rreturn.no_permission");
    }
    let rev = args.first().copied().unwrap_or("HEAD").trim();
    match rr_vcs::reset_branch(&game.world_root, None, rev) {
        Ok(cid) => {
            sync_head_state_from_disk(&game.world_root);
            let label = with_state(|st| st.active_ref_label());
            if rollback_commit_on_server_opts(game, &cid, &label, true) {
                format!(
                    "[RReturn] Reset branch '{}' to #{}.",
                    label,
                    rr_vcs::short_commit_id(&cid)
                )
            } else {
                format!(
                    "[RReturn] Failed to roll back to #{}.",
                    rr_vcs::short_commit_id(&cid)
                )
            }
        }
        Err(e) => format!("[RReturn] {e}"),
    }
}

pub fn handle_log_subcommand(game: &mut Game<'_>, args: &[&str]) -> String {
    let mut rev_spec: Option<&str> = None;
    let mut limit: usize = 32;
    let mut all_branches = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i] {
            "--all" => all_branches = true,
            "--json" => {}
            "-n" | "--limit" => {
                if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()) {
                    limit = v.clamp(1, 200);
                    i += 1;
                }
            }
            tok if tok.starts_with('-') => {}
            tok if rev_spec.is_none() => rev_spec = Some(tok),
            _ => {}
        }
        i += 1;
    }
    let entries = if all_branches {
        let mut all = Vec::new();
        for b in rr_vcs::list_branches(&game.world_root) {
            for e in rr_vcs::log_commits(&game.world_root, Some(&b.name), limit) {
                all.push((b.name.clone(), e));
            }
        }
        all.sort_by(|a, b| b.1.saved_at_unix.cmp(&a.1.saved_at_unix));
        all.truncate(limit);
        all
    } else {
        rr_vcs::log_commits(&game.world_root, rev_spec, limit)
            .into_iter()
            .map(|e| (String::new(), e))
            .collect()
    };
    let head_commit = with_state(|st| st.head_commit.clone());
    let commits_json: Vec<serde_json::Value> = entries
        .into_iter()
        .map(|(branch_hint, e)| {
            serde_json::json!({
                "id": e.id,
                "short_id": e.short_id,
                "parent": e.parent,
                "message": e.message,
                "kind": e.kind.as_str(),
                "game_time": e.game_time,
                "saved_at_unix": e.saved_at_unix,
                "guests_count": e.guests_count,
                "branches": e.branches_here,
                "branch_hint": if branch_hint.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(branch_hint) },
                "is_head": e.is_head,
            })
        })
        .collect();
    serde_json::to_string_pretty(&serde_json::json!({
        "head_commit": head_commit,
        "current_branch": with_state(|st| st.active_branch_name().map(str::to_owned)),
        "commits": commits_json,
    }))
    .unwrap_or_else(|_| "{}".to_owned())
}

pub fn handle_commit_delete_subcommand(
    game: &mut Game<'_>,
    args: &[&str],
    requester: Option<u128>,
) -> String {
    if !has_level_4_permission(game, requester) {
        return tr("command.rreturn.no_permission");
    }
    let rev = args.first().copied().unwrap_or("");
    match delete_commit_on_server(game, rev) {
        Ok(cid) => format!(
            "[RReturn] Deleted commit #{}.",
            rr_vcs::short_commit_id(&cid)
        ),
        Err(e) => format!("[RReturn] {e}"),
    }
}

pub fn handle_gc_subcommand(game: &mut Game<'_>, requester: Option<u128>) -> String {
    if !has_level_4_permission(game, requester) {
        return tr("command.rreturn.no_permission");
    }
    flush_and_wait_disk_persists(game);
    let rep = rr_vcs::gc_unreachable_objects(&game.world_root, &[]);
    serde_json::to_string_pretty(&serde_json::json!({
        "alive_commits": rep.alive_commits,
        "removed_commits": rep.removed_commits,
        "alive_objects": rep.alive_objects,
        "removed_objects": rep.removed_objects,
        "reclaimed_bytes": rep.reclaimed_bytes,
    }))
    .unwrap_or_else(|_| "{}".to_owned())
}
