//! Resolving live worktree paths and matching them against a checkout.

use super::*;

#[test]
fn retirement_reference_reads_honor_and_restore_git_deadlines() {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_millis(200);
    let entered = std::cell::Cell::new(false);
    let result = retirement_refs_with_deadline(Some(deadline), || {
        entered.set(true);
        assert_eq!(crate::git::active_git_deadline(), Some(deadline));
        std::thread::sleep(
            deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(2),
        );
        42
    });
    assert!(entered.get(), "the read must run before its deadline");
    assert_eq!(result, None);
    assert_eq!(crate::git::active_git_deadline(), None);

    let already_expired = Instant::now() - Duration::from_millis(1);
    assert_eq!(
        retirement_refs_with_deadline(Some(already_expired), || panic!(
            "expired reads must not start"
        )),
        None::<()>
    );

    crate::git::with_git_deadline(Duration::from_secs(5), || {
        let outer = crate::git::active_git_deadline();
        assert_eq!(
            retirement_refs_with_deadline(Some(Instant::now() + Duration::from_secs(10)), || {
                assert_eq!(crate::git::active_git_deadline(), outer);
                42
            }),
            Some(42)
        );
        assert_eq!(crate::git::active_git_deadline(), outer);
    });
}

#[test]
fn partial_live_path_index_is_discarded_when_deadline_expires_mid_scan() {
    let temporary = tempfile::tempdir().unwrap();
    let first_path = temporary.path().join("first");
    let second_path = temporary.path().join("second");
    std::fs::create_dir_all(&first_path).unwrap();
    std::fs::create_dir_all(&second_path).unwrap();
    let paths = [first_path.as_path(), second_path.as_path()];
    let resolved_count = std::sync::atomic::AtomicUsize::new(0);

    let resolved = resolve_worktree_paths_until(
        paths,
        || resolved_count.load(std::sync::atomic::Ordering::SeqCst) == 1,
        |path| {
            resolved_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            ResolvedWorktreePath::resolve(path)
        },
    );

    assert!(resolved.is_none(), "a partial index cannot be used");
    assert_eq!(
        resolved_count.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "expiry stops before the next path"
    );
}

/// Many paths resolve in parallel and keep their order; expiry still
/// yields no partial index.
#[test]
fn many_paths_resolve_in_parallel_in_order() {
    let temporary = tempfile::tempdir().unwrap();
    let owned = (0..40)
        .map(|index| {
            let path = temporary.path().join(format!("checkout-{index}"));
            std::fs::create_dir_all(&path).unwrap();
            path
        })
        .collect::<Vec<_>>();
    let paths = owned
        .iter()
        .map(std::path::PathBuf::as_path)
        .collect::<Vec<_>>();

    let resolved = resolve_worktree_paths_until(
        paths.iter().copied(),
        || false,
        ResolvedWorktreePath::resolve,
    )
    .unwrap();

    assert_eq!(resolved.len(), 40);
    for (resolved, path) in resolved.iter().zip(&owned) {
        assert_eq!(resolved.raw, *path);
    }
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let expired = resolve_worktree_paths_until(
        paths.iter().copied(),
        || calls.load(std::sync::atomic::Ordering::SeqCst) >= 5,
        |path| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            ResolvedWorktreePath::resolve(path)
        },
    );
    assert!(expired.is_none(), "a partial index cannot be used");
}

#[test]
fn live_overlap_index_preserves_component_and_missing_path_fallback() {
    let temporary = tempfile::tempdir().unwrap();
    let candidate_path = temporary.path().join("checkout");
    std::fs::create_dir_all(&candidate_path).unwrap();
    let candidate = ResolvedWorktreePath::resolve(&candidate_path);
    let missing_child = ResolvedWorktreePath::resolve(&candidate_path.join("not-created"));
    let sibling = ResolvedWorktreePath::resolve(&temporary.path().join("checkout-old"));

    assert_eq!(
        first_live_worktree_overlap(&candidate, &[missing_child]),
        Some((0, LiveOverlapEvidence::Overlap)),
        "a genuinely missing live path keeps the existing raw-path fallback"
    );
    assert_eq!(
        first_live_worktree_overlap(&candidate, &[sibling]),
        None,
        "path-prefix checks compare components rather than string prefixes"
    );
}

#[cfg(unix)]
#[test]
fn live_overlap_index_preserves_canonical_alias_and_git_directory_identity() {
    use std::os::unix::fs::symlink;

    let temporary = tempfile::tempdir().unwrap();
    let real = temporary.path().join("real");
    std::fs::create_dir_all(real.join("child")).unwrap();
    let alias = temporary.path().join("alias");
    symlink(&real, &alias).unwrap();
    let candidate = ResolvedWorktreePath::resolve(&real);
    let alias_child = ResolvedWorktreePath::resolve(&alias.join("child"));
    assert_eq!(
        first_live_worktree_overlap(&candidate, &[alias_child]),
        Some((0, LiveOverlapEvidence::Overlap)),
        "canonical aliases of nested live paths remain protected"
    );

    let git_dir = temporary.path().join("shared-git-dir");
    std::fs::create_dir_all(&git_dir).unwrap();
    let candidate_path = temporary.path().join("checkout-one");
    let live_path = temporary.path().join("checkout-two");
    for worktree in [&candidate_path, &live_path] {
        std::fs::create_dir_all(worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", git_dir.display()),
        )
        .unwrap();
    }
    let candidate = ResolvedWorktreePath::resolve(&candidate_path);
    let live = ResolvedWorktreePath::resolve(&live_path);
    assert_eq!(
        first_live_worktree_overlap(&candidate, &[live]),
        Some((0, LiveOverlapEvidence::Overlap)),
        "different recorded paths sharing a Git directory remain protected"
    );
}

#[test]
fn unknown_live_path_identity_blocks_instead_of_authorizing_cleanup() {
    let temporary = tempfile::tempdir().unwrap();
    let candidate_path = temporary.path().join("candidate");
    let live_path = temporary.path().join("live");
    std::fs::create_dir_all(candidate_path.join(".git")).unwrap();
    std::fs::create_dir_all(&live_path).unwrap();
    std::fs::write(live_path.join(".git"), "not a gitdir pointer\n").unwrap();

    let candidate = ResolvedWorktreePath::resolve(&candidate_path);
    let unknown_live = ResolvedWorktreePath::resolve(&live_path);
    assert_eq!(
        first_live_worktree_overlap(&candidate, &[unknown_live]),
        Some((0, LiveOverlapEvidence::Unknown)),
        "unreadable or malformed identity is not treated as a complete disjoint index"
    );
}

#[test]
fn live_overlap_index_keeps_the_first_matching_session_order() {
    let temporary = tempfile::tempdir().unwrap();
    let candidate_path = temporary.path().join("checkout");
    std::fs::create_dir_all(candidate_path.join("one")).unwrap();
    std::fs::create_dir_all(candidate_path.join("two")).unwrap();
    let candidate = ResolvedWorktreePath::resolve(&candidate_path);
    let first = ResolvedWorktreePath::resolve(&candidate_path.join("one"));
    let second = ResolvedWorktreePath::resolve(&candidate_path.join("two"));

    assert_eq!(
        first_live_worktree_overlap(&candidate, &[first, second]),
        Some((0, LiveOverlapEvidence::Overlap)),
        "the index returns the first overlapping live row in store order"
    );
}

#[cfg(unix)]
#[test]
fn checked_worktree_activity_uses_the_gitdir_pointer_not_checkout_basename() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    let original = PathBuf::from(&session.worktree_path);
    let renamed = original.with_file_name("checkout-with-different-name");
    let original_git_dir = crate::git::checked_worktree_git_dir(&original)
        .unwrap()
        .expect("the spawned checkout has a gitdir pointer");
    std::fs::rename(&original, &renamed).unwrap();
    let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    connection
        .execute(
            "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
            rusqlite::params![renamed.to_string_lossy(), session.id],
        )
        .unwrap();

    let current = broker.store().session(session.id).unwrap();
    let resolved_git_dir = crate::git::checked_worktree_git_dir(&renamed)
        .unwrap()
        .unwrap();
    assert_eq!(resolved_git_dir, original_git_dir);
    assert_ne!(
        resolved_git_dir.file_name(),
        renamed.file_name(),
        "the admin directory can have a name independent of the checkout"
    );
    assert!(
        crate::broker::checked_worktree_activity(broker.main_root(), &current)
            .unwrap()
            .is_some()
    );
}
