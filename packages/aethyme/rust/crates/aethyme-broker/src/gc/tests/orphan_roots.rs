//! Worktree roots no session owns.

use super::*;

/// The orphan-roots lane judges whole roots by their marker and origin;
/// it never classifies the entries inside one. A root holding only
/// retired checkouts' tombstones is therefore one whole-root candidate
/// while its origin is gone (no tombstone is listed as a checkout or as
/// a candidate of its own), and no candidate at all while its origin
/// exists.
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn an_orphan_root_holding_only_tombstones_is_judged_as_one_whole_root() {
    let (fixture, mut broker, root, _) = registered_orphan_fixture();
    std::fs::remove_file(broker.main_root().join(".aethyme/gc-journal.json")).unwrap();
    std::fs::remove_file(root.join("retained.txt")).unwrap();
    let tombstone = root.join("retired-checkout");
    std::fs::create_dir(&tombstone).unwrap();
    std::fs::write(
        tombstone.join("ARCHIVED-SESSION.txt"),
        "aethyme: retired session checkout\narchive: none\n",
    )
    .unwrap();
    assert!(crate::broker::is_checkout_tombstone(&tombstone));

    let plan = broker.gc_plan().unwrap();
    assert_eq!(plan.orphans.len(), 1, "{:?}", plan.blockers);
    assert_eq!(plan.orphans[0].worktree_root, root.to_string_lossy());
    assert!(
        plan.orphans
            .iter()
            .all(|orphan| !orphan.worktree_root.ends_with("retired-checkout")),
        "a tombstone is never a candidate of its own"
    );
    assert!(tombstone.join("ARCHIVED-SESSION.txt").is_file());

    // An existing origin keeps the root, tombstones and all.
    std::fs::create_dir(fixture.path().join("disappearing-origin")).unwrap();
    let plan = broker.gc_plan().unwrap();
    assert!(plan.orphans.is_empty(), "{:?}", plan.orphans);
    assert!(tombstone.join("ARCHIVED-SESSION.txt").is_file());
}

/// An orphaned root holding a recovery archive not proven landed (its
/// repository is gone, so none can be) is kept, and the plan names how
/// many and where; an archive appearing after review stops the apply.
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn an_orphan_root_holding_unproven_recovery_archives_is_kept() {
    // The fixture reviewed the root as an orphan and journaled the plan.
    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();

    let archive = root
        .join(crate::cleanup_resolve::POOL_RECOVERY_ARCHIVE_DIRECTORY)
        .join("example-key")
        .join("7-0123456789ab-1");
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::write(
        archive.join("manifest.json"),
        serde_json::json!({
            "session_id": 7,
            "staged_patch": {"bytes": 3},
            "unstaged_patch": {"bytes": 0},
            "untracked_files": [],
            "ignored_files": [],
        })
        .to_string(),
    )
    .unwrap();

    // Applying the plan reviewed before the archive appeared deletes
    // nothing.
    let report = broker.gc_apply(&digest).unwrap();
    assert!(
        report
            .failures
            .iter()
            .any(|line| line.contains("not proven landed")),
        "{:?}",
        report.failures
    );
    assert!(archive.join("manifest.json").is_file());
    assert!(root.join("retained.txt").is_file());

    let journal = broker.main_root().join(".aethyme/gc-journal.json");
    if journal.exists() {
        std::fs::remove_file(&journal).unwrap();
    }
    let plan = broker.gc_plan().unwrap();
    assert!(plan.orphans.is_empty(), "{:?}", plan.orphans);
    let blocker = plan
        .blockers
        .iter()
        .find(|blocker| blocker.kind == "orphan_root_holds_recovery_archives")
        .expect("the plan says why the root is kept");
    assert!(blocker.reason.contains("1 of 1"), "{}", blocker.reason);
    assert!(
        blocker
            .reason
            .contains(crate::cleanup_resolve::POOL_RECOVERY_ARCHIVE_DIRECTORY),
        "{}",
        blocker.reason
    );
    assert!(archive.join("manifest.json").is_file());
}

#[test]
fn excluding_orphan_roots_keeps_them_out_of_reviewed_cleanup() {
    let (_fixture, mut broker, root, _) = registered_orphan_fixture();
    std::fs::remove_file(broker.main_root().join(".aethyme/gc-journal.json")).unwrap();
    let scoped = broker.gc_plan_for_cli(false, true, true).unwrap();
    assert!(scoped.orphans.is_empty());
    assert!(
        scoped
            .blockers
            .iter()
            .any(|blocker| blocker.kind == "orphans_excluded")
    );
    assert!(!scoped.digest.is_empty(), "{:?}", scoped.deferred_checks);
    assert!(
        broker
            .gc_apply_for_cli(&scoped.digest, false, true, false)
            .is_err()
    );
    let report = broker
        .gc_apply_for_cli(&scoped.digest, false, true, true)
        .unwrap();
    assert!(report.complete);
    assert!(root.exists(), "excluded orphan must be retained");
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn a_discovery_parent_alias_matches_one_registered_root_without_unknown_bytes() {
    let (fixture, broker, root, _digest) = registered_orphan_fixture();
    let alias = fixture.path().join("aliased-container");
    std::os::unix::fs::symlink(root.parent().unwrap(), &alias).unwrap();
    let mut broker = broker.with_worktree_root(alias.join(root.file_name().unwrap()));
    let plan = broker.gc_plan().unwrap();
    assert_eq!(plan.orphans.len(), 1, "aliased roots must be counted once");
    assert_eq!(plan.orphans[0].worktree_root, root.to_string_lossy());
    assert!(
        !plan
            .deferred_checks
            .iter()
            .any(|check| check == "orphan_scan"),
        "a registered root reached through a parent alias has known ownership: {:?}",
        plan.blockers
    );
    assert!(
        !plan
            .blockers
            .iter()
            .any(|blocker| blocker.kind == "worktree_origin_uninspected")
    );
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn a_busy_orphan_claim_stays_journaled_until_a_later_apply_reclaims_it() {
    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
    let journal = load_journal(&journal_path).unwrap().unwrap();
    let database = broker.host_operation_database_path().unwrap();
    let held = crate::worktree_registry::claim_for_removal(
        &database,
        &root,
        journal.remaining_orphans[0]
            .ownership_fingerprint
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    let blocked = broker.gc_apply(&digest).unwrap();
    assert!(
        !blocked.complete,
        "contention must not be reported as completed deletion"
    );
    assert!(blocked.recovery_action.is_some());
    assert!(root.join("retained.txt").is_file());
    assert_eq!(
        load_journal(&journal_path)
            .unwrap()
            .unwrap()
            .remaining_orphans
            .len(),
        1
    );
    drop(held);
    let completed = broker.gc_apply(&digest).unwrap();
    assert!(completed.complete, "{completed:?}");
    assert_eq!(
        completed.orphans_removed,
        vec![root.to_string_lossy().into_owned()]
    );
    assert!(!root.exists());
    assert!(!journal_path.exists());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn orphan_deletion_io_failure_stays_journaled_and_resumes_after_recovery() {
    use std::os::unix::fs::PermissionsExt;

    struct RestorePermissions(PathBuf, std::fs::Permissions);
    impl Drop for RestorePermissions {
        fn drop(&mut self) {
            std::fs::set_permissions(&self.0, self.1.clone()).unwrap();
        }
    }

    // This regression must exercise a real permission failure, not pass
    // vacuously under an identity that bypasses filesystem permissions.
    assert_ne!(
        // SAFETY: geteuid has no arguments or pointer preconditions.
        unsafe { libc::geteuid() },
        0,
        "run this test as an unprivileged user"
    );
    let (fixture, mut broker, root, _digest) = registered_orphan_fixture();
    let healthy = root.parent().unwrap().join("z-healthy-root");
    let healthy_origin = fixture.path().join("healthy-origin");
    std::fs::create_dir(&healthy).unwrap();
    std::fs::create_dir(&healthy_origin).unwrap();
    let marker = crate::broker::WorktreeRootMarker {
        schema_version: crate::broker::WORKTREE_ROOT_SCHEMA_VERSION,
        repository_key: "healthy-historic-root".into(),
        repository_root: healthy_origin.clone(),
    };
    std::fs::write(
        healthy.join(WORKTREE_ROOT_MARKER),
        serde_json::to_vec(&marker).unwrap(),
    )
    .unwrap();
    std::fs::write(healthy.join("payload.txt"), "healthy payload").unwrap();
    crate::worktree_registry::register(
        &broker.host_operation_database_path().unwrap(),
        &healthy,
        &marker,
        crate::WorktreeRootSource::LibraryOverride,
    )
    .unwrap();
    std::fs::remove_dir(&healthy_origin).unwrap();
    let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
    std::fs::remove_file(&journal_path).unwrap();
    let plan = broker.gc_plan().unwrap();
    assert_eq!(plan.orphans.len(), 2);
    assert_eq!(plan.orphans[0].worktree_root, root.to_string_lossy());
    let digest = plan.digest.clone();
    write_journal(&journal_path, &GcJournal::from(plan)).unwrap();
    let child = root.join("temporarily-unreadable");
    std::fs::create_dir(&child).unwrap();
    std::fs::write(child.join("retained.txt"), "recoverable payload").unwrap();
    let restore = RestorePermissions(
        child.clone(),
        std::fs::metadata(&child).unwrap().permissions(),
    );
    std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o0)).unwrap();
    assert!(
        std::fs::read_dir(&child).is_err(),
        "permission denial must be real"
    );

    let blocked = broker.gc_apply(&digest).unwrap();
    assert!(!blocked.complete, "{blocked:?}");
    assert!(blocked.recovery_action.is_some());
    assert_eq!(
        blocked.orphans_removed,
        vec![healthy.to_string_lossy().into_owned()],
        "an unavailable root must not starve the healthy candidate behind it"
    );
    assert!(!healthy.exists());
    assert!(
        blocked
            .failures
            .iter()
            .any(|reason| reason.contains("retained in journal"))
    );
    assert_eq!(
        load_journal(&journal_path)
            .unwrap()
            .unwrap()
            .remaining_orphans
            .len(),
        1
    );
    assert!(root.join(WORKTREE_ROOT_MARKER).is_file());

    drop(restore);
    assert_eq!(
        std::fs::read_to_string(child.join("retained.txt")).unwrap(),
        "recoverable payload"
    );
    let completed = broker.gc_apply(&digest).unwrap();
    assert!(completed.complete, "{completed:?}");
    assert_eq!(
        completed.orphans_removed,
        vec![
            healthy.to_string_lossy().into_owned(),
            root.to_string_lossy().into_owned()
        ]
    );
    assert!(!root.exists());
    assert!(!journal_path.exists());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn a_legacy_orphan_authorization_is_revoked_before_fresh_review_can_remove_it() {
    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    let path = broker.main_root().join(".aethyme/gc-journal.json");
    let mut journal = load_journal(&path).unwrap().unwrap();
    journal.remaining_orphans[0].ownership_fingerprint = None;
    write_journal(&path, &journal).unwrap();
    let revoked = broker.gc_apply(&digest).unwrap();
    assert!(revoked.complete);
    assert!(revoked.orphans_removed.is_empty());
    assert!(
        revoked
            .failures
            .iter()
            .any(|reason| reason.contains("legacy orphan authorization revoked"))
    );
    assert!(root.join("retained.txt").is_file());
    assert!(
        !path.exists(),
        "revoked authorization must not trap later reviewed plans"
    );
    let fresh = broker.gc_plan().unwrap();
    assert_eq!(fresh.orphans.len(), 1);
    let applied = broker.gc_apply(&fresh.digest).unwrap();
    assert!(applied.complete);
    assert_eq!(
        applied.orphans_removed,
        vec![root.to_string_lossy().into_owned()]
    );
    assert!(!root.exists());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn changed_orphan_evidence_revokes_only_the_old_authorization_and_allows_fresh_review() {
    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    let marker = crate::worktree_registry::read_marker(&root).unwrap();
    std::fs::create_dir(&marker.repository_root).unwrap();
    let revoked = broker.gc_apply(&digest).unwrap();
    assert!(revoked.complete);
    assert!(revoked.orphans_removed.is_empty());
    assert!(
        revoked
            .failures
            .iter()
            .any(|reason| reason.contains("authorization revoked"))
    );
    assert!(root.join("retained.txt").is_file());
    std::fs::remove_dir(&marker.repository_root).unwrap();
    let fresh = broker.gc_plan().unwrap();
    assert_eq!(fresh.orphans.len(), 1);
    assert_eq!(
        fresh.orphans[0].worktree_root,
        root.to_string_lossy().as_ref()
    );
    // Authorization digests describe the candidate set, not the time of
    // review. Restoring the same origin absence can reproduce that set.
    // The revoked journal must be retired so a newly reviewed plan is
    // independently revalidated instead of resuming stale authority.
    assert!(!broker.main_root().join(".aethyme/gc-journal.json").exists());
    let applied = broker.gc_apply(&fresh.digest).unwrap();
    assert!(applied.complete);
    assert!(!root.exists());
}
