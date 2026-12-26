use super::super::{Game, Screen};
use super::capture_timeline::create_commit_on_server_opts;
use super::commands_admin::collect_server_slot_snapshot;
use super::commands_vcs::{
    delete_branch_on_server, delete_commit_on_server, sync_head_state_from_disk,
};
use super::disk_persist::{dispatch_pending_disk_persists, record_client_commit_cursor};
use super::disk_schema_entities::DiskUiSnapshot;
use super::policy::{has_cheat_permission, has_level_4_permission, resolve_local_client_policy};
use super::restore::{checkout_and_rollback_on_server, rollback_commit_on_server_opts};
use super::restore_client::apply_client_rollback_with_ui_preopened;
use super::settings_catalog::UiTab;
use super::settings_ui_draw::{PendingSlotOp, SettingsUiMode, SettingsUiState};
use super::settings_ui_state::{is_world_settings_ui_open, with_ui_state_cell};
use super::status_hud::{status_hud_begin, status_hud_finish, StatusOpKind};
use super::telemetry::mod_chat;
use super::types::{tr, tr_args, with_state, with_state_mut, SlotUiEntry, MOD_ID};
use super::ui_snapshot::{
    cache_client_ui_slot, get_cached_client_ui_slot, resolve_ui_world_root,
    set_active_ui_world_root, ClientUiSnapshot, UiScreenKind,
};
use super::ui_snapshot_menus::capture_client_ui_snapshot;
use super::ui_snapshot_restore::{close_client_container_local, preopen_client_ui_on_server};
use std::sync::Arc;

pub struct ServerBranchUiSnap {
    pub head_state: rr_vcs::HeadState,
    pub head_commit: Option<String>,
    pub branches: Vec<rr_vcs::BranchInfo>,
    pub expanded_branch: Option<String>,
    pub expanded_commits: Vec<rr_vcs::CommitLogEntry>,
    pub all_commits: Vec<rr_vcs::CommitLogEntry>,
    pub world_root: std::path::PathBuf,
    pub can_admin: bool,
    pub can_save: bool,
}

fn collect_server_branch_ui_snap(
    srv: &mut Game<'_>,
    desired_expanded: Option<&str>,
) -> ServerBranchUiSnap {
    let _ = collect_server_slot_snapshot(srv);
    let head_state = rr_vcs::read_head(&srv.world_root);
    let head_commit = rr_vcs::resolve_head_commit(&srv.world_root);
    let branches = rr_vcs::list_branches(&srv.world_root);
    let expanded_branch = desired_expanded
        .filter(|b| branches.iter().any(|x| x.name == *b))
        .map(str::to_owned)
        .or_else(|| head_state.branch_name().filter(|b| branches.iter().any(|x| x.name == *b)).map(str::to_owned))
        .or_else(|| branches.first().map(|b| b.name.clone()));
    let expanded_commits = match expanded_branch.as_deref() {
        Some(b) => rr_vcs::log_commits(&srv.world_root, Some(b), 24),
        None => match head_commit.as_deref() {
            Some(cid) => rr_vcs::log_commits(&srv.world_root, Some(cid), 24),
            None => Vec::new(),
        },
    };
    let all_commits = rr_vcs::list_all_commits(&srv.world_root, 120);
    ServerBranchUiSnap {
        head_state,
        head_commit,
        branches,
        expanded_branch,
        expanded_commits,
        all_commits,
        world_root: srv.world_root.clone(),
        can_admin: has_level_4_permission(srv, None),
        can_save: has_cheat_permission(srv, None),
    }
}

fn sync_branches_into_ui(ui: &mut SettingsUiState, snap: ServerBranchUiSnap) {
    ui.slots = snap
        .branches
        .iter()
        .map(|b| SlotUiEntry {
            name: b.name.clone(),
            exists: b.tip_commit.is_some(),
            game_time: b.game_time,
            saved_at_unix: b.saved_at_unix,
            guests_count: b.guests_count,
            is_active: b.is_active,
        })
        .collect();
    ui.head_state = snap.head_state;
    ui.head_commit = snap.head_commit;
    ui.branches = snap.branches;
    ui.expanded_branch = snap.expanded_branch;
    ui.expanded_commits = snap.expanded_commits;
    ui.all_commits = snap.all_commits;
    if !snap.world_root.as_os_str().is_empty() {
        ui.thumb_world_root = snap.world_root;
    }
    ui.slots_can_admin = snap.can_admin;
    ui.slots_can_save = snap.can_save;
    ui.slots_loaded = true;
}

pub fn set_branch_feedback(msg: String, is_err: bool) {
    with_ui_state_cell(|cell| {
        cell.borrow_mut().slot_feedback = Some((msg, is_err));
    });
}

pub fn refresh_slots_from_server(game: &mut Game<'_>) {
    reset_missing_slot_thumbs();
    let desired_exp = with_ui_state_cell(|cell| cell.borrow().expanded_branch.clone());
    if let Some(ref server) = game.integrated {
        if let Some(snap) = server.call(move |srv| collect_server_branch_ui_snap(srv, desired_exp.as_deref())) {
            let h = snap.head_state.clone();
            let c = snap.head_commit.clone();
            with_state_mut(|st| st.sync_head(h, c));
            with_ui_state_cell(|cell| {
                sync_branches_into_ui(&mut cell.borrow_mut(), snap);
            });
        }
    } else {
        let can_admin = has_level_4_permission(game, None);
        let can_save = has_cheat_permission(game, None);
        let head_state = with_state(|st| st.head_state.clone());
        let head_commit = with_state(|st| st.head_commit.clone());
        with_ui_state_cell(|cell| {
            let mut ui = cell.borrow_mut();
            ui.head_state = head_state;
            ui.head_commit = head_commit;
            ui.slots_can_admin = can_admin;
            ui.slots_can_save = can_save;
            ui.slots_loaded = true;
        });
    }
}

pub fn queue_commit_from_input(ui: &mut SettingsUiState) {
    ui.slot_confirm_action = None;
    if !ui.slots_can_save {
        ui.slot_feedback = Some((tr("command.rreturn.no_permission"), true));
        return;
    }
    let msg = ui.slot_input.trim().to_owned();
    ui.pending_slot_op = Some(PendingSlotOp::CommitHead(msg));
}

pub fn queue_create_branch_from_input(ui: &mut SettingsUiState) {
    ui.slot_confirm_action = None;
    if !ui.slots_can_save {
        ui.slot_feedback = Some((tr("command.rreturn.no_permission"), true));
        return;
    }
    let name = ui.slot_input.trim().to_owned();
    if !rr_vcs::is_valid_branch_name(&name) {
        ui.slot_feedback = Some((tr("rreturn.ui.slots.invalid_name"), true));
        return;
    }
    ui.pending_slot_op = Some(PendingSlotOp::CreateBranch(name, None));
}

pub fn queue_apply_rename_from_input(ui: &mut SettingsUiState) {
    ui.slot_confirm_action = None;
    let Some(old_name) = ui.renaming_branch.clone() else {
        return;
    };
    let new_name = ui.slot_input.trim().to_owned();
    if !rr_vcs::is_valid_branch_name(&new_name) {
        ui.slot_feedback = Some((tr("rreturn.ui.slots.invalid_name"), true));
        return;
    }
    if old_name == new_name {
        ui.renaming_branch = None;
        ui.slot_input.clear();
        ui.slot_input_focused = false;
        return;
    }
    ui.pending_slot_op = Some(PendingSlotOp::RenameBranch(old_name, new_name));
}

pub fn queue_apply_commit_rename_from_input(ui: &mut SettingsUiState) {
    ui.slot_confirm_action = None;
    let Some(cid) = ui.renaming_commit.clone() else {
        return;
    };
    let new_msg = ui.slot_input.trim().to_owned();
    ui.pending_slot_op = Some(PendingSlotOp::RenameCommit(cid, new_msg));
}

pub fn queue_fork_from_commit(ui: &mut SettingsUiState, commit_id: String) {
    ui.slot_confirm_action = None;
    if !ui.slots_can_save {
        ui.slot_feedback = Some((tr("command.rreturn.no_permission"), true));
        return;
    }
    let raw = ui.slot_input.trim().to_owned();
    let name = if raw.is_empty() {
        let base = format!("branch-{}", rr_vcs::short_commit_id(&commit_id));
        if !ui.branches.iter().any(|b| b.name == base) {
            base
        } else {
            let mut idx = 2usize;
            loop {
                let cand = format!("{base}-{idx}");
                if !ui.branches.iter().any(|b| b.name == cand) {
                    break cand;
                }
                idx += 1;
            }
        }
    } else if rr_vcs::is_valid_branch_name(&raw) {
        raw
    } else {
        ui.slot_feedback = Some((tr("rreturn.ui.slots.invalid_name"), true));
        return;
    };
    ui.pending_slot_op = Some(PendingSlotOp::CreateBranch(name, Some(commit_id)));
}

fn finish_client_rollback_from_ui(
    game: &mut Game<'_>,
    cid: &str,
    preopened: Option<(Option<Arc<ClientUiSnapshot>>, Option<i32>)>,
    chat_msg: &str,
) {
    with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        ui.pending_open = false;
        ui.pending_close = false;
        ui.slot_input_focused = false;
        ui.slot_confirm_action = None;
        ui.renaming_branch = None;
        ui.renaming_commit = None;
        ui.slot_feedback = None;
        ui.slots_loaded = false;
    });
    game.mod_screen_close(MOD_ID);
    close_client_container_local(game);
    game.screen = Screen::Playing;
    apply_client_rollback_with_ui_preopened(game, cid, true, true, preopened);
    status_hud_finish(true);
    mod_chat(game, chat_msg);
}

fn exec_commit_op(
    game: &mut Game<'_>,
    explicit_branch: Option<String>,
    message: String,
) {
    if game.integrated.is_none() {
        set_branch_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
        return;
    }
    let pre_cursor = (
        game.world.chunks.touch_cursor(),
        game.world.chunks.membership_revision(),
    );
    let dim = game.dim;
    let mut ui_snap = capture_client_ui_snapshot(game);
    if ui_snap.screen == UiScreenKind::Mod {
        ui_snap.screen = UiScreenKind::Playing;
    }
    let desired_exp = with_ui_state_cell(|cell| cell.borrow().expanded_branch.clone());
    if let Some(ref server) = game.integrated {
        status_hud_begin(StatusOpKind::Save);
        let ui_disk_srv = DiskUiSnapshot::from_live(&ui_snap);
        let res = server.call(move |srv| {
            if !has_cheat_permission(srv, None) {
                let snap = collect_server_branch_ui_snap(srv, desired_exp.as_deref());
                return (false, None, srv.world_root.clone(), snap);
            }
            let cid = create_commit_on_server_opts(
                srv,
                None,
                explicit_branch.as_deref(),
                rr_vcs::CommitKind::Manual,
                &message,
                true,
                Some(ui_disk_srv),
            );
            let exp_after = explicit_branch.as_deref().or(desired_exp.as_deref());
            let snap = collect_server_branch_ui_snap(srv, exp_after);
            (true, cid, srv.world_root.clone(), snap)
        });
        if let Some((perm, saved_cid, srv_root, snap)) = res {
            set_active_ui_world_root(&srv_root);
            let h = snap.head_state.clone();
            let c = snap.head_commit.clone();
            with_state_mut(|st| st.sync_head(h, c));
            if perm && let Some(ref cid) = saved_cid {
                record_client_commit_cursor(cid, dim, pre_cursor);
                cache_client_ui_slot(cid, Arc::new(ui_snap));
                if !srv_root.as_os_str().is_empty() {
                    enqueue_commit_thumbnail(srv_root.clone(), cid.clone(), true);
                }
                server.post(|srv| dispatch_pending_disk_persists(srv));
                status_hud_finish(true);
                with_ui_state_cell(|cell| {
                    let mut ui = cell.borrow_mut();
                    ui.slot_input.clear();
                    ui.slot_input_focused = false;
                    ui.slot_confirm_action = None;
                    sync_branches_into_ui(&mut ui, snap);
                    ui.slot_feedback = Some((
                        tr_args("rreturn.ui.slots.msg.saved", &[rr_vcs::short_commit_id(cid)]),
                        false,
                    ));
                });
            } else {
                status_hud_finish(false);
                with_ui_state_cell(|cell| {
                    let mut ui = cell.borrow_mut();
                    sync_branches_into_ui(&mut ui, snap);
                    ui.slot_feedback = Some((
                        tr(if !perm {
                            "command.rreturn.no_permission"
                        } else {
                            "command.rreturn.set.failed"
                        }),
                        true,
                    ));
                });
            }
        }
    }
}

pub fn flush_slot_ui_ops(game: &mut Game<'_>) {
    let (active_tab, mode, op) = with_ui_state_cell(|cell| {
        let mut ui = cell.borrow_mut();
        (ui.active_tab, ui.mode, ui.pending_slot_op.take())
    });
    if mode != SettingsUiMode::World {
        return;
    }
    let Some(op) = op else {
        if active_tab == UiTab::Slots
            && is_world_settings_ui_open(game)
            && !with_ui_state_cell(|cell| cell.borrow().slots_loaded)
        {
            refresh_slots_from_server(game);
        }
        return;
    };
    match op {
        PendingSlotOp::Refresh => refresh_slots_from_server(game),
        PendingSlotOp::ExpandBranch(branch) => {
            if let Some(ref server) = game.integrated
                && let Some(snap) =
                    server.call(move |srv| collect_server_branch_ui_snap(srv, Some(&branch)))
            {
                with_ui_state_cell(|cell| sync_branches_into_ui(&mut cell.borrow_mut(), snap));
            }
        }
        PendingSlotOp::CommitHead(msg) => exec_commit_op(game, None, msg),
        PendingSlotOp::CommitBranch(branch, msg) => exec_commit_op(game, Some(branch), msg),
        PendingSlotOp::CreateBranch(name, start_rev) => {
            if !rr_vcs::is_valid_branch_name(&name) {
                set_branch_feedback(tr("rreturn.ui.slots.invalid_name"), true);
                return;
            }
            let Some(ref server) = game.integrated else {
                set_branch_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            };
            let switch_to = start_rev.is_none();
            let res = server.call(move |srv| {
                if !has_cheat_permission(srv, None) {
                    return (
                        Err(tr("command.rreturn.no_permission")),
                        collect_server_branch_ui_snap(srv, None),
                    );
                }
                let r = rr_vcs::create_branch(
                    &srv.world_root,
                    &name,
                    start_rev.as_deref(),
                    switch_to,
                    false,
                );
                if r.is_ok() {
                    sync_head_state_from_disk(&srv.world_root);
                }
                let snap = collect_server_branch_ui_snap(srv, Some(&name));
                (r.map(|_| (name, start_rev)), snap)
            });
            if let Some((result, snap)) = res {
                let h = snap.head_state.clone();
                let c = snap.head_commit.clone();
                with_state_mut(|st| st.sync_head(h, c));
                with_ui_state_cell(|cell| {
                    let mut ui = cell.borrow_mut();
                    sync_branches_into_ui(&mut ui, snap);
                    match result {
                        Ok((bname, None)) => {
                            ui.slot_input.clear();
                            ui.slot_input_focused = false;
                            ui.slot_feedback = Some((
                                tr_args("rreturn.ui.slots.msg.created", &[&bname]),
                                false,
                            ));
                        }
                        Ok((bname, Some(cid))) => {
                            ui.slot_input.clear();
                            ui.slot_input_focused = false;
                            ui.slot_feedback = Some((
                                tr_args(
                                    "rreturn.ui.slots.msg.forked",
                                    &[&bname, rr_vcs::short_commit_id(&cid)],
                                ),
                                false,
                            ));
                        }
                        Err(e) => {
                            ui.slot_feedback = Some((e, true));
                        }
                    }
                });
            }
        }
        PendingSlotOp::RenameBranch(old_name, new_name) => {
            let Some(ref server) = game.integrated else {
                set_branch_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            };
            let res = server.call(move |srv| {
                let r = rr_vcs::rename_branch(&srv.world_root, &old_name, &new_name, false);
                if r.is_ok() {
                    sync_head_state_from_disk(&srv.world_root);
                }
                let exp = if r.is_ok() { Some(new_name.as_str()) } else { None };
                let snap = collect_server_branch_ui_snap(srv, exp);
                (r.map(|()| (old_name, new_name)), snap)
            });
            if let Some((result, snap)) = res {
                let h = snap.head_state.clone();
                let c = snap.head_commit.clone();
                with_state_mut(|st| st.sync_head(h, c));
                with_ui_state_cell(|cell| {
                    let mut ui = cell.borrow_mut();
                    sync_branches_into_ui(&mut ui, snap);
                    match result {
                        Ok((o, n)) => {
                            ui.renaming_branch = None;
                            ui.slot_input.clear();
                            ui.slot_input_focused = false;
                            ui.slot_feedback = Some((
                                tr_args("rreturn.ui.slots.msg.renamed", &[&o, &n]),
                                false,
                            ));
                        }
                        Err(e) => ui.slot_feedback = Some((e, true)),
                    }
                });
            }
        }
        PendingSlotOp::RenameCommit(cid, new_msg) => {
            let Some(ref server) = game.integrated else {
                set_branch_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            };
            let desired_exp = with_ui_state_cell(|cell| cell.borrow().expanded_branch.clone());
            let res = server.call(move |srv| {
                let r = rr_vcs::rename_commit_message(&srv.world_root, &cid, &new_msg);
                let snap = collect_server_branch_ui_snap(srv, desired_exp.as_deref());
                (r, snap)
            });
            if let Some((result, snap)) = res {
                let h = snap.head_state.clone();
                let c = snap.head_commit.clone();
                with_state_mut(|st| st.sync_head(h, c));
                with_ui_state_cell(|cell| {
                    let mut ui = cell.borrow_mut();
                    sync_branches_into_ui(&mut ui, snap);
                    match result {
                        Ok(rec) => {
                            ui.renaming_commit = None;
                            ui.slot_input.clear();
                            ui.slot_input_focused = false;
                            let lbl = if rec.message.is_empty() {
                                format!("#{}", rr_vcs::short_commit_id(&rec.id))
                            } else {
                                rec.message
                            };
                            ui.slot_feedback = Some((
                                tr_args("rreturn.ui.slots.msg.moment_renamed", &[&lbl]),
                                false,
                            ));
                        }
                        Err(e) => ui.slot_feedback = Some((e, true)),
                    }
                });
            }
        }
        PendingSlotOp::DeleteBranch(name) => {
            let Some(ref server) = game.integrated else {
                set_branch_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            };
            let desired_exp = with_ui_state_cell(|cell| cell.borrow().expanded_branch.clone());
            let res = server.call(move |srv| {
                if !has_level_4_permission(srv, None) {
                    return (
                        false,
                        false,
                        name,
                        collect_server_branch_ui_snap(srv, desired_exp.as_deref()),
                    );
                }
                let deleted = delete_branch_on_server(srv, &name);
                let exp_next = desired_exp.filter(|b| b != &name);
                let snap = collect_server_branch_ui_snap(srv, exp_next.as_deref());
                (true, deleted, name, snap)
            });
            if let Some((perm, deleted, name, snap)) = res {
                let h = snap.head_state.clone();
                let c = snap.head_commit.clone();
                with_state_mut(|st| st.sync_head(h, c));
                with_ui_state_cell(|cell| {
                    let mut ui = cell.borrow_mut();
                    ui.slot_confirm_action = None;
                    if deleted && ui.renaming_branch.as_deref() == Some(&name) {
                        ui.renaming_branch = None;
                    }
                    sync_branches_into_ui(&mut ui, snap);
                    ui.slot_feedback = Some((
                        if !perm {
                            tr("command.rreturn.no_permission")
                        } else if deleted {
                            tr_args("rreturn.ui.slots.msg.deleted", &[&name])
                        } else {
                            tr_args("command.rreturn.load.slot_failed", &[&name])
                        },
                        !(perm && deleted),
                    ));
                });
            }
        }
        PendingSlotOp::DeleteCommit(cid) => {
            let Some(ref server) = game.integrated else {
                set_branch_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            };
            let desired_exp = with_ui_state_cell(|cell| cell.borrow().expanded_branch.clone());
            let res = server.call(move |srv| {
                if !has_level_4_permission(srv, None) {
                    return (
                        Err(tr("command.rreturn.no_permission")),
                        collect_server_branch_ui_snap(srv, desired_exp.as_deref()),
                    );
                }
                let r = delete_commit_on_server(srv, &cid);
                let snap = collect_server_branch_ui_snap(srv, desired_exp.as_deref());
                (r, snap)
            });
            if let Some((result, snap)) = res {
                let h = snap.head_state.clone();
                let c = snap.head_commit.clone();
                with_state_mut(|st| st.sync_head(h, c));
                if let Ok(ref deleted_cid) = result {
                    invalidate_slot_thumb(game, deleted_cid);
                }
                with_ui_state_cell(|cell| {
                    let mut ui = cell.borrow_mut();
                    ui.slot_confirm_action = None;
                    if let Ok(ref deleted_cid) = result
                        && ui.renaming_commit.as_deref() == Some(deleted_cid.as_str())
                    {
                        ui.renaming_commit = None;
                    }
                    sync_branches_into_ui(&mut ui, snap);
                    match result {
                        Ok(deleted_cid) => {
                            ui.slot_feedback = Some((
                                tr_args(
                                    "rreturn.ui.slots.msg.commit_deleted",
                                    &[rr_vcs::short_commit_id(&deleted_cid)],
                                ),
                                false,
                            ));
                        }
                        Err(e) => ui.slot_feedback = Some((e, true)),
                    }
                });
            }
        }
        PendingSlotOp::SwitchBranch(branch) => {
            if !rr_vcs::is_valid_branch_name(&branch) {
                set_branch_feedback(tr("rreturn.ui.slots.invalid_name"), true);
                return;
            }
            let Some(ref server) = game.integrated else {
                set_branch_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            };
            let ui_root = resolve_ui_world_root(&game.world_root);
            let expected_cid = rr_vcs::resolve_commit_id(&ui_root, &branch).ok();
            let preloaded_ui = expected_cid.as_deref().and_then(get_cached_client_ui_slot);
            let local_policy = resolve_local_client_policy(game, false);
            if expected_cid.is_some() {
                status_hud_begin(StatusOpKind::Rollback);
            }
            let res = server.call(move |srv| {
                let has_tip = rr_vcs::resolve_commit_id(&srv.world_root, &branch).is_ok();
                if !has_tip {
                    let r = rr_vcs::switch_branch(&srv.world_root, &branch);
                    if r.is_ok() {
                        sync_head_state_from_disk(&srv.world_root);
                    }
                    let snap = collect_server_branch_ui_snap(srv, Some(&branch));
                    return (true, false, srv.world_root.clone(), None, String::new(), snap, branch, r.err());
                }
                if !has_level_4_permission(srv, None) {
                    let snap = collect_server_branch_ui_snap(srv, Some(&branch));
                    return (
                        false,
                        false,
                        srv.world_root.clone(),
                        None,
                        String::new(),
                        snap,
                        branch,
                        Some(tr("command.rreturn.no_permission")),
                    );
                }
                match checkout_and_rollback_on_server(srv, &branch, Some(&branch), true) {
                    Ok((_, cid)) => {
                        let matched_ui =
                            preloaded_ui.filter(|_| expected_cid.as_deref() == Some(cid.as_str()));
                        let pre = preopen_client_ui_on_server(srv, &cid, matched_ui, &local_policy);
                        let snap = collect_server_branch_ui_snap(srv, Some(&branch));
                        (true, true, srv.world_root.clone(), Some(pre), cid, snap, branch, None)
                    }
                    Err(e) => {
                        let snap = collect_server_branch_ui_snap(srv, Some(&branch));
                        (true, false, srv.world_root.clone(), None, String::new(), snap, branch, Some(e))
                    }
                }
            });
            if let Some((perm, rolled_back, srv_root, preopened, cid, snap, bname, err_opt)) = res {
                set_active_ui_world_root(&srv_root);
                let h = snap.head_state.clone();
                let c = snap.head_commit.clone();
                with_state_mut(|st| st.sync_head(h, c));
                if !perm || err_opt.is_some() {
                    status_hud_finish(false);
                    with_ui_state_cell(|cell| {
                        let mut ui = cell.borrow_mut();
                        sync_branches_into_ui(&mut ui, snap);
                        ui.slot_feedback = Some((err_opt.unwrap_or_default(), true));
                    });
                } else if rolled_back {
                    with_ui_state_cell(|cell| sync_branches_into_ui(&mut cell.borrow_mut(), snap));
                    let msg = tr_args("rreturn.ui.slots.msg.selected", &[&bname]);
                    finish_client_rollback_from_ui(game, &cid, preopened, &msg);
                } else {
                    with_ui_state_cell(|cell| {
                        let mut ui = cell.borrow_mut();
                        sync_branches_into_ui(&mut ui, snap);
                        ui.slot_feedback = Some((tr_args("rreturn.ui.slots.msg.selected", &[&bname]), false));
                    });
                }
            }
        }
        PendingSlotOp::CheckoutCommit(branch_hint, cid) => {
            let Some(ref server) = game.integrated else {
                set_branch_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            };
            let preloaded_ui = get_cached_client_ui_slot(&cid);
            let local_policy = resolve_local_client_policy(game, false);
            status_hud_begin(StatusOpKind::Rollback);
            let res = server.call(move |srv| {
                if !has_level_4_permission(srv, None) {
                    let snap = collect_server_branch_ui_snap(srv, branch_hint.as_deref());
                    return (
                        Err(tr("command.rreturn.no_permission")),
                        srv.world_root.clone(),
                        None,
                        snap,
                    );
                }
                match checkout_and_rollback_on_server(srv, &cid, branch_hint.as_deref(), true) {
                    Ok((head, actual_cid)) => {
                        let pre = preopen_client_ui_on_server(srv, &actual_cid, preloaded_ui, &local_policy);
                        let snap = collect_server_branch_ui_snap(srv, branch_hint.as_deref());
                        (Ok((head, actual_cid)), srv.world_root.clone(), Some(pre), snap)
                    }
                    Err(e) => {
                        let snap = collect_server_branch_ui_snap(srv, branch_hint.as_deref());
                        (Err(e), srv.world_root.clone(), None, snap)
                    }
                }
            });
            if let Some((result, srv_root, preopened, snap)) = res {
                set_active_ui_world_root(&srv_root);
                let h = snap.head_state.clone();
                let c = snap.head_commit.clone();
                with_state_mut(|st| st.sync_head(h, c));
                with_ui_state_cell(|cell| sync_branches_into_ui(&mut cell.borrow_mut(), snap));
                match result {
                    Ok((head, actual_cid)) => {
                        let short = rr_vcs::short_commit_id(&actual_cid).to_owned();
                        let msg = match head {
                            rr_vcs::HeadState::Branch { branch } => {
                                tr_args("rreturn.ui.slots.msg.selected", &[&branch])
                            }
                            _ => tr_args("rreturn.ui.slots.msg.detached", &[&short]),
                        };
                        finish_client_rollback_from_ui(game, &actual_cid, preopened, &msg);
                    }
                    Err(e) => {
                        status_hud_finish(false);
                        set_branch_feedback(e, true);
                    }
                }
            }
        }
        PendingSlotOp::ResetBranch(branch, cid) => {
            let Some(ref server) = game.integrated else {
                set_branch_feedback(tr("rreturn.ui.slots.remote_unsupported"), true);
                return;
            };
            let preloaded_ui = get_cached_client_ui_slot(&cid);
            let local_policy = resolve_local_client_policy(game, false);
            status_hud_begin(StatusOpKind::Rollback);
            let res = server.call(move |srv| {
                if !has_level_4_permission(srv, None) {
                    let snap = collect_server_branch_ui_snap(srv, Some(&branch));
                    return (
                        Err(tr("command.rreturn.no_permission")),
                        srv.world_root.clone(),
                        None,
                        snap,
                    );
                }
                match rr_vcs::reset_branch(&srv.world_root, Some(&branch), &cid) {
                    Ok(actual_cid) => {
                        sync_head_state_from_disk(&srv.world_root);
                        if rollback_commit_on_server_opts(srv, &actual_cid, &branch, true) {
                            let pre = preopen_client_ui_on_server(srv, &actual_cid, preloaded_ui, &local_policy);
                            let snap = collect_server_branch_ui_snap(srv, Some(&branch));
                            (Ok((branch, actual_cid)), srv.world_root.clone(), Some(pre), snap)
                        } else {
                            let snap = collect_server_branch_ui_snap(srv, Some(&branch));
                            (Err("Rollback failed.".to_owned()), srv.world_root.clone(), None, snap)
                        }
                    }
                    Err(e) => {
                        let snap = collect_server_branch_ui_snap(srv, Some(&branch));
                        (Err(e), srv.world_root.clone(), None, snap)
                    }
                }
            });
            if let Some((result, srv_root, preopened, snap)) = res {
                set_active_ui_world_root(&srv_root);
                let h = snap.head_state.clone();
                let c = snap.head_commit.clone();
                with_state_mut(|st| st.sync_head(h, c));
                with_ui_state_cell(|cell| sync_branches_into_ui(&mut cell.borrow_mut(), snap));
                match result {
                    Ok((bname, actual_cid)) => {
                        let msg = tr_args(
                            "rreturn.ui.slots.msg.reset",
                            &[&bname, rr_vcs::short_commit_id(&actual_cid)],
                        );
                        finish_client_rollback_from_ui(game, &actual_cid, preopened, &msg);
                    }
                    Err(e) => {
                        status_hud_finish(false);
                        set_branch_feedback(e, true);
                    }
                }
            }
        }
    }
}
