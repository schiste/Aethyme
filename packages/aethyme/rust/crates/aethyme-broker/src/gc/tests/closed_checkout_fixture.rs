//! Closed checkouts with build caches for the sweep to find.

use super::*;

pub(super) fn closed_artifact_sweep_fixture() -> (
    tempfile::TempDir,
    crate::test_storage::TestStorage,
    Broker,
    PathBuf,
) {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    std::fs::write(
        root.join(".gitignore"),
        "/.aethyme/\n/target/\n/ignored-data/\n/ignored-root.txt\n",
    )
    .unwrap();
    git(&root, &["add", "README.md", ".gitignore"]);
    git(&root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = false\nstrict = false\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(&root.canonicalize().unwrap()).unwrap();
    (temporary, storage, broker, root.canonicalize().unwrap())
}

pub(super) fn closed_artifact_cache(broker: &mut Broker, name: &str) -> (i64, PathBuf, PathBuf) {
    let session = broker.start_worktree(name, None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    broker
        .close_abandoning_unpushed(session.id, "closed artifact sweep fixture")
        .unwrap();
    let alias_snapshot = broker.refresh_cleanup_cohort_aliases(None).unwrap();
    assert!(
        alias_snapshot.is_some_and(|state| {
            state.complete && state.pending_dirty_rows == 0 && state.unresolved_rows == 0
        }),
        "fixture must finish the bounded closed-checkout alias inventory before the sweep"
    );
    let cache = worktree.join("target");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
    std::fs::write(cache.join("payload"), b"fixture cache").unwrap();
    (session.id, worktree, cache)
}

pub(super) fn enable_closed_artifact_sweep(root: &Path) {
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();
}

pub(super) fn enable_ignored_directory_sweep(root: &Path) {
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = false\nstrict = false\nignored_directory_sweep = true\n",
    )
    .unwrap();
}

pub(super) fn set_closed_worktree_grace(root: &Path, hours: u32) {
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        format!(
            "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = {hours}\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n"
        ),
    )
    .unwrap();
}

pub(super) fn unknown_ignored_directory(worktree: &Path) -> (PathBuf, PathBuf) {
    let ignored_directory = worktree.join("ignored-data");
    std::fs::create_dir_all(&ignored_directory).unwrap();
    std::fs::write(
        ignored_directory.join("unique-dataset.sqlite"),
        b"opaque ignored payload",
    )
    .unwrap();
    let standalone_ignored_file = worktree.join("ignored-root.txt");
    std::fs::write(&standalone_ignored_file, b"standalone ignored file").unwrap();
    (ignored_directory, standalone_ignored_file)
}

pub(super) fn managed_test_artifact_producer(
    primary_root: &Path,
    checkout_root: &Path,
    session_id: i64,
    invocation: &str,
) -> crate::file_lock::artifact_use::ArtifactUseProducer {
    match crate::file_lock::artifact_use::begin_artifact_use(
        primary_root,
        checkout_root,
        session_id,
        invocation,
    )
    .unwrap()
    {
        crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => *producer,
        crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => {
            panic!("Unix artifact-use admission should be available in this fixture")
        }
    }
}

pub(super) fn run_closed_artifact_sweep(
    broker: &mut Broker,
    root: &Path,
    session_id: i64,
) -> (bool, usize) {
    let policy = load_retention_policy(root).unwrap();
    let (outcome, _) = broker
        .sweep_artifacts_autonomously_with_deadlines(
            &policy,
            ArtifactSweepScope::ClosedSession(session_id),
            None,
            None,
            None,
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        )
        .unwrap();
    (outcome.complete, outcome.directories_reclaimed)
}
