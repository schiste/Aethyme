//! Removing a tree without following links.

use super::*;

/// Build a `target/` holding `files` files spread over subdirectories,
/// large enough that no plausible deadline removes it in one pass.
fn populated_target(root: &Path, files: usize) -> PathBuf {
    let target = dir(root, "rust/target");
    std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();
    for index in 0..files {
        let bucket = dir(&target, &format!("debug/deps/{}", index % 16));
        std::fs::write(bucket.join(format!("{index}.rlib")), b"artifact").unwrap();
    }
    target
}

#[test]
fn an_interrupted_removal_stays_the_build_cache_it_was() {
    let tmp = tempfile::tempdir().unwrap();
    let target = populated_target(tmp.path(), 3000);
    let witness = artifact_witness_for(&target).unwrap().deferrable_entry();

    // A budget that expires mid-tree is the normal case on a broker open,
    // not an error: what must hold is that every observable intermediate
    // state is still recognisable as the same candidate. Lose that and a
    // removal too large for one budget can never be resumed -- which is
    // exactly how a half-deleted tree became permanent.
    let mut passes = 0;
    loop {
        let deadline = Some(Instant::now() + Duration::from_millis(2));
        let outcome = remove_condemned_tree(&target, witness, deadline).unwrap();
        passes += 1;
        assert!(passes < 10_000, "removal made no progress");
        if outcome == TreeRemoval::Complete {
            break;
        }
        assert!(
            artifact_witness_for(&target).is_some(),
            "an interrupted removal must leave a directory GC can still classify"
        );
    }
    assert!(!target.exists());
}

#[test]
fn removing_what_is_already_gone_is_the_outcome_not_a_failure() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("rust")).unwrap();
    let missing = tmp.path().join("rust/target");
    assert_eq!(
        remove_condemned_tree(&missing, Some("CACHEDIR.TAG"), None).unwrap(),
        TreeRemoval::Complete
    );
}

#[test]
fn pinned_removal_handles_nested_trees_and_missing_leaves() {
    let tmp = tempfile::tempdir().unwrap();
    let nested = dir(tmp.path(), "target/debug");
    std::fs::write(nested.join(".DS_Store"), "finder\n").unwrap();

    assert_eq!(
        remove_condemned_tree(&nested, None, None).unwrap(),
        TreeRemoval::Complete
    );
    assert!(!nested.exists());
    assert_eq!(
        remove_condemned_tree(&tmp.path().join("target/absent"), None, None).unwrap(),
        TreeRemoval::Complete
    );
    assert_eq!(
        remove_condemned_tree(&tmp.path().join("target"), None, None).unwrap(),
        TreeRemoval::Complete
    );
}

#[test]
fn a_symlinked_entry_is_unlinked_rather_than_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = dir(tmp.path(), "outside");
    std::fs::write(outside.join("keep.txt"), "keep\n").unwrap();
    let target = dir(tmp.path(), "target");
    std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, target.join("linked")).unwrap();

    assert_eq!(
        remove_condemned_tree(&target, Some("CACHEDIR.TAG"), None).unwrap(),
        TreeRemoval::Complete
    );
    assert!(
        outside.join("keep.txt").exists(),
        "following a symlink out of the tree would delete unrelated files"
    );
}
