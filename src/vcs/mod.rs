pub mod objects;
pub mod store;
pub mod types;

#[cfg(test)]
mod tests;

pub use objects::{
    branch_ref_path, commit_dir, commit_meta_path, commit_thumb_path, commit_tree_dir, commits_dir,
    gc_unreachable_objects, head_file_path, ingest_file_to_store, is_world_save_rel_path,
    link_object_to_path, materialize_commit_tree, object_path, objects_dir,
    read_commit_blob_bytes, refs_heads_dir, restore_commit_world_files, rreturn_dir, sha256_bytes,
    sha256_file, store_object_bytes, write_commit_tree_files,
};
pub use store::{
    attach_branch_no_checkout, branch_exists, checkout_revision, commit_has_tree,
    create_branch, delete_branch, delete_commit, delete_commit_if_unreferenced,
    finalize_commit_record, list_all_commits, list_branches, log_commits,
    prepare_new_commit_target, read_commit, read_head, rename_branch, rename_commit_message,
    reset_branch, resolve_commit_id, resolve_head_commit, resolve_revision, switch_branch,
    trim_branch_history, write_commit_meta, write_head,
};
pub use types::{
    AUTOSAVE_BRANCH, BranchInfo, BranchRef, CommitKind, CommitLogEntry, CommitRecord,
    DEFAULT_AUTOSAVE_MAX_COMMITS, DEFAULT_MAIN_BRANCH, GcStats, HeadState, ResolvedRevision,
};

pub fn is_valid_branch_name(name: &str) -> bool {
    let len = name.len();
    (1..=32).contains(&len)
        && name != "HEAD"
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn short_commit_id(id: &str) -> &str {
    let end = id.len().min(7);
    &id[..end]
}
