//! Repositories, brokers and rows more than one topic starts from.

use super::*;

/// Make `root` a repository with one commit.
pub(super) fn commit_fixture(root: &Path) {
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
}

pub(super) fn pacing_fixture_broker(root: &Path) -> (crate::test_storage::TestStorage, Broker) {
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "init"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(root).unwrap();
    (storage, broker)
}

pub(super) fn test_worker_retry_pending(
    broker: &mut Broker,
    now: i64,
) -> Result<bool, BrokerOpError> {
    let namespace = broker.ensure_artifact_sweep_namespace()?;
    worker_retry_pending(broker.store(), &namespace, now)
}

/// Set one indexed row's resolution error, as a failed lookup stores it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn set_cohort_resolution_error(
    broker: &mut Broker,
    session_id: i64,
    error: Option<&str>,
) {
    assert_eq!(
        broker
            .store()
            .connection()
            .execute(
                "UPDATE cleanup_cohort_scan_rows SET resolution_error = ?2
                     WHERE session_id = ?1",
                rusqlite::params![session_id, error],
            )
            .unwrap(),
        1
    );
}

pub(super) fn git(repo: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[cfg(unix)]
pub(super) fn age_open_session_for_retirement(
    broker: &mut crate::Broker,
    session_id: i64,
    worktree_path: &Path,
) {
    let missing_worktree =
        worktree_path.with_file_name(format!("missing-retirement-worktree-{session_id}"));
    let old = now_ms().saturating_sub(80 * 60 * 60 * 1_000);
    let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    connection
        .execute(
            "UPDATE sessions SET created_at = ?1, updated_at = ?1,
                 last_activity_at = ?1, worktree_path = ?2 WHERE id = ?3",
            rusqlite::params![old, missing_worktree.to_string_lossy().as_ref(), session_id],
        )
        .unwrap();
}

pub(super) fn repository_with_pending_gc_journal() -> (
    tempfile::TempDir,
    PathBuf,
    crate::test_storage::TestStorage,
    PathBuf,
) {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    commit_fixture(&root);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nartifact_sweep_budget_ms = 0\nstartup_budget_ms = 5000\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    // Fresh storage has no managed-worktree registry yet. Establish its
    // root registration through the real lifecycle so the orphan inventory
    // can finish before publishing a confirmed recovery journal.
    let _binding_session = broker
        .start_worktree("confirmed GC journal fixture", None)
        .unwrap();
    let plan = broker.gc_plan().unwrap();
    assert_eq!(
        plan.digest.len(),
        64,
        "fixture GC plan must be complete: {:?}",
        plan.deferred_checks
    );
    let journal_path = root.join(".aethyme/gc-journal.json");
    // Model a crash after a complete operator-reviewed plan was durably
    // published, before its first apply step.
    write_journal(&journal_path, &GcJournal::from(plan)).unwrap();
    due_check::request_due_check(broker.store_ref());
    drop(broker);
    (temporary, root, storage, journal_path)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn registered_orphan_fixture() -> (tempfile::TempDir, Broker, PathBuf, String) {
    let fixture = tempfile::tempdir().unwrap();
    let repo = fixture.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "fixture\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "/.aethyme/\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "init"]);
    std::fs::create_dir(repo.join(".aethyme")).unwrap();
    std::fs::write(
        repo.join(".aethyme/broker.toml"),
        "[retention]\norphan_worktree_roots_days = 0\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    let database = fixture.path().join("host-state/host-operations.db");
    // This constructor performs local migration/backfill, without startup
    // maintenance, so host coordination is private before any GC work.
    let mut broker = Broker::open_for_compatibility_backfill(&repo)
        .unwrap()
        .with_host_operation_database(&database)
        .with_worktree_root(fixture.path().join("current-root"));
    let origin = fixture.path().join("disappearing-origin");
    let root = fixture.path().join("historical-placement/exact-root");
    std::fs::create_dir(&origin).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let marker = crate::broker::WorktreeRootMarker {
        schema_version: crate::broker::WORKTREE_ROOT_SCHEMA_VERSION,
        repository_key: "historic-owned-root".into(),
        repository_root: origin.clone(),
    };
    std::fs::write(
        root.join(WORKTREE_ROOT_MARKER),
        serde_json::to_vec(&marker).unwrap(),
    )
    .unwrap();
    std::fs::write(
        root.join("retained.txt"),
        "retained until reviewed deletion\n",
    )
    .unwrap();
    crate::worktree_registry::register(
        &database,
        &root,
        &marker,
        crate::WorktreeRootSource::LibraryOverride,
    )
    .unwrap();
    std::fs::remove_dir(&origin).unwrap();
    let plan = broker.gc_plan().unwrap();
    assert_eq!(
        plan.orphans.len(),
        1,
        "historical placement must be discovered"
    );
    let digest = plan.digest.clone();
    write_journal(
        &repo.join(".aethyme/gc-journal.json"),
        &GcJournal::from(plan),
    )
    .unwrap();
    (fixture, broker, root.canonicalize().unwrap(), digest)
}

pub(super) fn dir(root: &Path, relative: &str) -> PathBuf {
    let path = root.join(relative);
    std::fs::create_dir_all(&path).unwrap();
    path
}
