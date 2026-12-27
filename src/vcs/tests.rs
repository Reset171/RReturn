use super::*;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;

fn temp_repo(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rreturn_vcs_test_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_commit(
    root: &std::path::Path,
    branch: Option<&str>,
    kind: CommitKind,
    msg: &str,
    game_time: i64,
    files: &[(&str, &[u8])],
) -> CommitRecord {
    let mut blobs = BTreeMap::new();
    for (rel, bytes) in files {
        let sha = store_object_bytes(root, bytes).unwrap();
        blobs.insert((*rel).to_owned(), sha);
    }
    let (rec, _) = prepare_new_commit_target(
        root,
        branch,
        kind,
        msg.to_owned(),
        game_time,
        game_time,
        1_700_000_000 + game_time as u64,
        1,
        "minecraft:overworld",
        blobs,
    )
    .unwrap();
    finalize_commit_record(root, rec, true).unwrap()
}

#[test]
fn sha256_matches_nist_vectors() {
    assert_eq!(
        sha256_bytes(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_bytes(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn branch_name_validation_rejects_head_and_traversal() {
    assert!(is_valid_branch_name("main"));
    assert!(is_valid_branch_name("autosave"));
    assert!(is_valid_branch_name("boss_prep-2"));
    assert!(!is_valid_branch_name("HEAD"));
    assert!(!is_valid_branch_name(""));
    assert!(!is_valid_branch_name("../bad"));
    assert!(!is_valid_branch_name("a/b"));
    assert!(!is_valid_branch_name(&"x".repeat(33)));
}

#[test]
fn commit_chain_deduplicates_objects_and_supports_detached_head() {
    let root = temp_repo("detached");
    assert_eq!(read_head(&root), HeadState::Branch { branch: "main".into() });
    assert_eq!(resolve_head_commit(&root), None);

    let c1 = make_commit(
        &root,
        None,
        CommitKind::Manual,
        "base",
        100,
        &[("checkpoint.rrsn", b"snap1"), ("level.dat", b"lvl1"), ("dimensions/minecraft/overworld/region/r.0.0.mca", b"shared_region_bytes")],
    );
    let c2 = make_commit(
        &root,
        None,
        CommitKind::Hotkey,
        "second",
        200,
        &[("checkpoint.rrsn", b"snap2"), ("level.dat", b"lvl2"), ("dimensions/minecraft/overworld/region/r.0.0.mca", b"shared_region_bytes")],
    );
    assert_eq!(c2.parent.as_deref(), Some(c1.id.as_str()));

    let history = log_commits(&root, Some("main"), 10);
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].id, c2.id);
    assert_eq!(history[1].id, c1.id);
    assert_eq!(resolve_commit_id(&root, "main~1").unwrap(), c1.id);
    assert_eq!(resolve_commit_id(&root, &c1.id[..6]).unwrap(), c1.id);

    // Roll back to older commit C1 -> HEAD becomes Detached(c1), main remains on c2.
    let (head_after_co, cid) = checkout_revision(&root, &c1.id, Some("main")).unwrap();
    assert_eq!(cid, c1.id);
    assert_eq!(head_after_co, HeadState::Detached { commit: c1.id.clone() });
    assert_eq!(resolve_commit_id(&root, "main").unwrap(), c2.id);

    // Committing while detached creates child of c1 without overwriting c2 on main.
    let e1 = make_commit(
        &root,
        None,
        CommitKind::Hotkey,
        "alt",
        250,
        &[("checkpoint.rrsn", b"snap_alt"), ("level.dat", b"lvl_alt"), ("dimensions/minecraft/overworld/region/r.0.0.mca", b"shared_region_bytes")],
    );
    assert_eq!(e1.parent.as_deref(), Some(c1.id.as_str()));
    assert_eq!(read_head(&root), HeadState::Detached { commit: e1.id.clone() });
    assert_eq!(resolve_commit_id(&root, "main").unwrap(), c2.id);

    // Promote detached chain into a named branch.
    let created = create_branch(&root, "experiment", None, true, false).unwrap();
    assert_eq!(created.as_deref(), Some(e1.id.as_str()));
    assert_eq!(read_head(&root), HeadState::Branch { branch: "experiment".into() });
    assert_eq!(resolve_commit_id(&root, "experiment~1").unwrap(), c1.id);

    // Verify shared object stored once in objects/.
    let shared_sha = sha256_bytes(b"shared_region_bytes");
    assert!(object_path(&root, &shared_sha).is_file());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn can_delete_main_and_last_branch_and_gc_cleans_objects() {
    let root = temp_repo("delete_main");
    let c1 = make_commit(&root, None, CommitKind::Manual, "m1", 10, &[("checkpoint.rrsn", b"main_only_blob")]);
    let unique_sha = c1.blobs["checkpoint.rrsn"].clone();

    // Deleting main when it is active and only branch leaves 0 branches and HeadState::None.
    let next_head = delete_branch(&root, "main").unwrap();
    assert_eq!(next_head, HeadState::None);
    assert!(list_branches(&root).is_empty());

    let stats = gc_unreachable_objects(&root, &[]);
    assert_eq!(stats.removed_commits, 1);
    assert!(stats.removed_objects >= 1);
    assert!(!object_path(&root, &unique_sha).exists());

    // Subsequent commit while HeadState::None creates main again automatically.
    let c_reborn = make_commit(&root, None, CommitKind::Hotkey, "fresh", 20, &[("checkpoint.rrsn", b"reborn")]);
    assert_eq!(c_reborn.parent, None);
    assert_eq!(read_head(&root), HeadState::Branch { branch: "main".into() });
    assert_eq!(list_branches(&root).len(), 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn autosave_branch_isolated_and_trims_without_losing_forked_commits() {
    let root = temp_repo("autosave_trim");
    let m1 = make_commit(&root, None, CommitKind::Manual, "player", 50, &[("checkpoint.rrsn", b"p1")]);

    let a1 = make_commit(&root, Some(AUTOSAVE_BRANCH), CommitKind::Autosave, "a1", 100, &[("checkpoint.rrsn", b"a1")]);
    let a2 = make_commit(&root, Some(AUTOSAVE_BRANCH), CommitKind::Autosave, "a2", 200, &[("checkpoint.rrsn", b"a2")]);
    let a3 = make_commit(&root, Some(AUTOSAVE_BRANCH), CommitKind::Autosave, "a3", 300, &[("checkpoint.rrsn", b"a3")]);

    // Player HEAD stays attached to main at m1.
    assert_eq!(read_head(&root), HeadState::Branch { branch: "main".into() });
    assert_eq!(resolve_head_commit(&root).as_deref(), Some(m1.id.as_str()));

    // Player branches off old autosave a1.
    create_branch(&root, "salvage", Some(&a1.id), false, false).unwrap();

    // Trim autosave to 1 commit (keeps a3 only); a2 becomes unreachable, a1 stays alive via salvage!
    let trimmed = trim_branch_history(&root, AUTOSAVE_BRANCH, 1);
    assert_eq!(trimmed, 2);
    let gc = gc_unreachable_objects(&root, &[]);
    assert_eq!(gc.removed_commits, 1); // a2 removed
    assert!(read_commit(&root, &a3.id).is_some());
    assert!(read_commit(&root, &a1.id).is_some());
    assert!(read_commit(&root, &a2.id).is_none());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn restore_world_files_replaces_changed_and_prunes_future_files() {
    let root = temp_repo("restore_world");
    let mut stat_cache = HashMap::new();

    // Create source live files and ingest via stat cache.
    fs::create_dir_all(root.join("dimensions/minecraft/overworld/region")).unwrap();
    fs::write(root.join("level.dat"), b"level_v1").unwrap();
    fs::write(root.join("dimensions/minecraft/overworld/region/r.0.0.mca"), b"mca_v1").unwrap();

    let s_lvl = ingest_file_to_store(&root, &root.join("level.dat"), "level.dat", &mut stat_cache).unwrap();
    let s_mca = ingest_file_to_store(
        &root,
        &root.join("dimensions/minecraft/overworld/region/r.0.0.mca"),
        "dimensions/minecraft/overworld/region/r.0.0.mca",
        &mut stat_cache,
    )
    .unwrap();
    let mut blobs = BTreeMap::new();
    blobs.insert("level.dat".into(), s_lvl);
    blobs.insert("dimensions/minecraft/overworld/region/r.0.0.mca".into(), s_mca);

    let (rec, _) = prepare_new_commit_target(
        &root,
        None,
        CommitKind::Manual,
        "world".into(),
        10,
        10,
        10,
        1,
        "minecraft:overworld",
        blobs,
    )
    .unwrap();

    // Simulate future gameplay mutation and extra future region file.
    fs::write(root.join("level.dat"), b"level_future").unwrap();
    fs::write(root.join("dimensions/minecraft/overworld/region/r.5.5.mca"), b"future_mca").unwrap();

    let (changed, mca_changed) = restore_commit_world_files(&root, &rec, false).unwrap();
    assert_eq!(changed, 2);
    assert!(mca_changed);
    assert_eq!(fs::read(root.join("level.dat")).unwrap(), b"level_v1");
    assert!(!root.join("dimensions/minecraft/overworld/region/r.5.5.mca").exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn list_all_commits_orders_newest_classifies_autosave_and_renames_message() {
    let root = temp_repo("all_commits_feed");
    let m1 = make_commit(&root, None, CommitKind::Manual, "start", 10, &[("checkpoint.rrsn", b"m1")]);
    let a1 = make_commit(
        &root,
        Some(AUTOSAVE_BRANCH),
        CommitKind::Autosave,
        "",
        20,
        &[("checkpoint.rrsn", b"a1")],
    );
    let _ = fs::write(commit_thumb_path(&root, &m1.id), b"fake_png");

    let all = list_all_commits(&root, 50);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].id, a1.id);
    assert!(all[0].is_autosave);
    assert!(!all[0].has_thumb);
    assert_eq!(all[1].id, m1.id);
    assert!(!all[1].is_autosave);
    assert!(all[1].has_thumb);
    assert!(all[1].is_head);

    let updated = rename_commit_message(&root, &m1.id, "  Before Boss\n").unwrap();
    assert_eq!(updated.message, "Before Boss");
    let after = list_all_commits(&root, 50);
    assert_eq!(after.iter().find(|c| c.id == m1.id).unwrap().message, "Before Boss");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn restore_world_files_racy_same_len_edit_is_never_skipped() {
    let root = temp_repo("racy_stat_guard");
    fs::write(root.join("level.dat"), b"level_aaaa").unwrap();
    let mut cache = HashMap::new();
    let mut blobs = BTreeMap::new();
    blobs.insert(
        "level.dat".to_owned(),
        ingest_file_to_store(&root, &root.join("level.dat"), "level.dat", &mut cache).unwrap(),
    );
    let (rec, _) = prepare_new_commit_target(
        &root,
        None,
        CommitKind::Manual,
        "racy".to_owned(),
        10,
        10,
        1,
        1,
        "minecraft:overworld",
        blobs,
    )
    .unwrap();

    // Immediately overwrite with exact same byte length inside the 2s racy window.
    fs::write(root.join("level.dat"), b"level_bbbb").unwrap();
    let (changed, _) = restore_commit_world_files(&root, &rec, false).unwrap();
    assert_eq!(changed, 1);
    assert_eq!(fs::read(root.join("level.dat")).unwrap(), b"level_aaaa");

    // Second restore with no mutations must skip cleanly.
    let (changed2, _) = restore_commit_world_files(&root, &rec, false).unwrap();
    assert_eq!(changed2, 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn restore_world_files_byte_exact_skips_identical_and_catches_tail_mca_edit() {
    let root = temp_repo("byte_exact_mca");
    let region_dir = root.join("dimensions/minecraft/overworld/region");
    fs::create_dir_all(&region_dir).unwrap();
    let mca_rel = "dimensions/minecraft/overworld/region/r.0.0.mca";
    let mca_path = root.join(mca_rel);
    let orig_mca = vec![0x5Au8; 192 * 1024 + 13];
    fs::write(&mca_path, &orig_mca).unwrap();
    fs::write(root.join("level.dat"), b"level_v1").unwrap();

    let mut cache = HashMap::new();
    let mut blobs = BTreeMap::new();
    blobs.insert(
        mca_rel.to_owned(),
        ingest_file_to_store(&root, &mca_path, mca_rel, &mut cache).unwrap(),
    );
    blobs.insert(
        "level.dat".to_owned(),
        ingest_file_to_store(&root, &root.join("level.dat"), "level.dat", &mut cache).unwrap(),
    );
    let (rec, _) = prepare_new_commit_target(
        &root,
        None,
        CommitKind::Manual,
        "mca_exact".to_owned(),
        10,
        10,
        1,
        1,
        "minecraft:overworld",
        blobs,
    )
    .unwrap();

    // Even with force=true, byte-identical files must not be rewritten or flag mca_changed.
    let (changed0, mca0) = restore_commit_world_files(&root, &rec, true).unwrap();
    assert_eq!(changed0, 0);
    assert!(!mca0);

    // Mutate only the very last byte of the .mca file (same length, inside racy window).
    let mut edited_mca = orig_mca.clone();
    *edited_mca.last_mut().unwrap() ^= 0xFF;
    fs::write(&mca_path, &edited_mca).unwrap();

    let (changed1, mca1) = restore_commit_world_files(&root, &rec, false).unwrap();
    assert_eq!(changed1, 1);
    assert!(mca1);
    assert_eq!(fs::read(&mca_path).unwrap(), orig_mca);

    // Mutate only non-.mca metadata -> changed=1, mca_changed=false.
    fs::write(root.join("level.dat"), b"level_v2").unwrap();
    let (changed2, mca2) = restore_commit_world_files(&root, &rec, false).unwrap();
    assert_eq!(changed2, 1);
    assert!(!mca2);
    assert_eq!(fs::read(root.join("level.dat")).unwrap(), b"level_v1");

    let _ = fs::remove_dir_all(&root);
}
