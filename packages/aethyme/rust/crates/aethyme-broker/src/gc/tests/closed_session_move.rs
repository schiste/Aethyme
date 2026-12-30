//! What `finish` does with a cache too large to unlink while it waits.

use super::*;

/// Sweep the closed session with no time to unlink anything directly.
fn sweep_without_direct_removal(
    broker: &mut Broker,
    root: &Path,
    session_id: i64,
) -> (bool, usize) {
    crate::gc::sweep::DIRECT_REMOVAL_FOR_TEST.set(Some(Duration::ZERO));
    let outcome = run_closed_artifact_sweep(broker, root, session_id);
    crate::gc::sweep::DIRECT_REMOVAL_FOR_TEST.set(None);
    outcome
}

/// A cache with more entries than an expired allowance unlinks.
fn large_cache(broker: &mut Broker, name: &str) -> (i64, PathBuf, PathBuf) {
    let (session_id, worktree, cache) = closed_artifact_cache(broker, name);
    for index in 0..20 {
        let crate_dir = cache.join(format!("debug/crate-{index}"));
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::write(crate_dir.join("out.o"), b"object").unwrap();
    }
    (session_id, worktree, cache)
}

fn trash_rows_of(broker: &Broker, session_id: i64) -> usize {
    broker
        .checkout_trash_rows()
        .values()
        .flat_map(|entries| entries.values())
        .filter(|row| row.session_id == session_id && row.stripped && !row.pending)
        .count()
}

#[test]
fn a_cache_too_large_to_unlink_at_finish_is_moved_to_the_trash() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, cache) = large_cache(&mut broker, "large cache");
    enable_closed_artifact_sweep(&root);

    let outcome = sweep_without_direct_removal(&mut broker, &root, session_id);

    assert_eq!(outcome, (true, 1), "nothing is left to resume");
    assert!(!cache.exists(), "the checkout no longer holds the cache");
    assert!(worktree.join("README.md").is_file(), "tracked files stay");
    assert_eq!(trash_rows_of(&broker, session_id), 1);
    assert!(
        !broker.checkout_retirement_owns(session_id),
        "a moved cache never stands for the checkout"
    );
}

#[test]
fn a_cache_that_cannot_be_moved_is_unlinked_within_the_removal_budget() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, cache) = large_cache(&mut broker, "no trash");
    enable_closed_artifact_sweep(&root);
    // A file where the pool's trash directory belongs refuses every move.
    let trash = worktree
        .parent()
        .unwrap()
        .join(crate::checkout_trash::TRASH_DIR);
    std::fs::write(&trash, b"not a directory").unwrap();

    let outcome = sweep_without_direct_removal(&mut broker, &root, session_id);

    assert_eq!(outcome, (true, 1), "the removal finished as before");
    assert!(!cache.exists());
    assert_eq!(trash_rows_of(&broker, session_id), 0);
}
