//! Removals that stopped part-way.

use super::*;

#[test]
fn interrupted_tree_reports_entries_unlinked_before_its_cursor_stalls() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("target");
    // An expired budget may unlink one flat leaf, but must not descend
    // into an arbitrary directory chain before checking that budget.
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("first"), b"first").unwrap();
    std::fs::write(cache.join("second"), b"second").unwrap();

    let (outcome, entries_reclaimed) =
        tree_removal::remove_condemned_tree_with_progress(&cache, None, Some(Instant::now()))
            .unwrap();

    assert_eq!(outcome, TreeRemoval::Interrupted);
    assert_eq!(
        entries_reclaimed, 1,
        "report the single successful unlink before the expired budget stops this pass"
    );
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
    assert!(cache.exists(), "the interrupted cache remains resumable");
}

/// Each case is rejected by exactly one guard, so each guard is proved on
/// its own rather than masked by the others.
#[test]
fn a_remembered_tree_is_resumed_only_when_every_guard_holds() {
    let root_dir = tempfile::tempdir().unwrap();
    let root = root_dir.path();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.join(".pnpm-store")).unwrap();
    std::fs::create_dir_all(root.join("web/node_modules")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(outside.path().join("node_modules")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
    std::fs::create_dir_all(root.join("real/node_modules")).unwrap();
    std::os::unix::fs::symlink(root.join("real"), root.join("inner-link")).unwrap();

    assert_eq!(
        interrupted_tree_state(root, &root.join(".pnpm-store"), &[]),
        InterruptedTreeState::Resume
    );
    assert_eq!(
        interrupted_tree_state(root, &root.join("web/node_modules"), &[]),
        InterruptedTreeState::Resume
    );
    // Component guard only: canonically inside root, no symlink, an
    // artefact name -- but it is spelled with `..`.
    assert_eq!(
        interrupted_tree_state(root, &root.join("a/../.pnpm-store"), &[]),
        InterruptedTreeState::Revoked("unsafe_path_components")
    );
    // Name guard only: a real directory inside root, but not a cache.
    assert_eq!(
        interrupted_tree_state(root, &root.join("src"), &[]),
        InterruptedTreeState::Revoked("not_unattended_artifact")
    );
    assert_eq!(
        interrupted_tree_state(root, &root.join("src"), &["src".to_string()]),
        InterruptedTreeState::Revoked("not_unattended_artifact")
    );
    std::fs::create_dir(root.join("custom-cache")).unwrap();
    assert_eq!(
        interrupted_tree_state(
            root,
            &root.join("custom-cache"),
            &["custom-cache".to_string()]
        ),
        InterruptedTreeState::Resume
    );
    // Symlink guard only: the link resolves inside root.
    assert_eq!(
        interrupted_tree_state(root, &root.join("inner-link/node_modules"), &[]),
        InterruptedTreeState::Blocked("symlink_component")
    );
    // A link leaving root.
    assert_eq!(
        interrupted_tree_state(root, &root.join("link/node_modules"), &[]),
        InterruptedTreeState::Blocked("symlink_component")
    );
    // Not under root at all, and root itself.
    assert_eq!(
        interrupted_tree_state(root, &outside.path().join("node_modules"), &[]),
        InterruptedTreeState::Revoked("outside_worktree")
    );
    assert_eq!(
        interrupted_tree_state(root, root, &[]),
        InterruptedTreeState::Revoked("unsafe_path_components")
    );
    // Gone.
    assert_eq!(
        interrupted_tree_state(root, &root.join("node_modules"), &[]),
        InterruptedTreeState::Revoked("path_missing")
    );
}

#[test]
fn interrupted_path_queue_reads_legacy_values_and_stays_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    let first = tmp
        .path()
        .join("first/target")
        .to_string_lossy()
        .into_owned();
    let second = tmp
        .path()
        .join("second/target")
        .to_string_lossy()
        .into_owned();

    assert_eq!(
        decode_interrupted_paths(Some(&first)).unwrap(),
        vec![first.clone()]
    );
    let encoded = encode_interrupted_paths(&[first.clone(), second.clone()]).unwrap();
    assert!(encoded.starts_with('['));
    assert_eq!(
        decode_interrupted_paths(Some(&encoded)).unwrap(),
        vec![first.clone(), second]
    );
    assert_eq!(
        encode_interrupted_paths(std::slice::from_ref(&first)).as_deref(),
        Some(first.as_str())
    );
    assert!(decode_interrupted_paths(Some("relative/target")).is_err());

    let too_many = (0..=ARTIFACT_SWEEP_INTERRUPTED_PATHS_MAX)
        .map(|index| {
            tmp.path()
                .join(format!("{index}/target"))
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    assert!(encode_interrupted_paths(&too_many).is_none());
    let oversized = format!(
        "{}/{}",
        tmp.path().display(),
        "x".repeat(ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES)
    );
    assert!(decode_interrupted_paths(Some(&oversized)).is_err());
}

#[test]
fn an_interrupted_path_blocks_completion_without_starving_other_closed_caches() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
    git(root, &["add", "README.md", ".gitignore"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();

    let mut make_closed = |label: &str| {
        let session = broker.start_worktree(label, None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        std::fs::write(worktree.join("landed.txt"), format!("{label}\n")).unwrap();
        git(&worktree, &["add", "landed.txt"]);
        git(&worktree, &["commit", "-qm", label]);
        aethyme_testkit::land_as_pull_request(
            broker.main_root(),
            &session.branch,
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        assert!(
            broker
                .finish_with_options(
                    session.id,
                    crate::FinishOptions {
                        keep_worktree: true,
                    },
                )
                .unwrap()
                .closed
        );
        let cache = worktree.join("target");
        std::fs::create_dir_all(cache.join("debug")).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
        std::fs::write(cache.join("debug/build.bin"), vec![b'x'; 128]).unwrap();
        (session.id, cache)
    };

    let (first_id, first_cache) = make_closed("first closed cache");
    let (later_id, later_cache) = make_closed("later closed cache");
    assert!(first_id < later_id);
    let active = broker
        .start_worktree("active-marker-blocker", None)
        .unwrap();
    let blocker = PathBuf::from(&active.worktree_path).join("target");
    std::fs::create_dir_all(&blocker).unwrap();
    std::fs::write(blocker.join("keep"), b"active\n").unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
        .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
        .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, blocker.to_str().unwrap())
        .unwrap();
    let policy = load_retention_policy(root).unwrap();
    let mut pass_complete = true;

    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            7,
            Some(1),
            Some(Duration::from_secs(10)),
            |broker, policy, remaining| {
                let deadline = remaining.map(|remaining| Instant::now() + remaining);
                let result = broker.sweep_artifacts_autonomously_with_deadline(
                    policy,
                    ArtifactSweepScope::AutomaticContinuation,
                    deadline,
                );
                if let Ok((outcome, _)) = &result {
                    pass_complete = outcome.complete;
                }
                result
            },
        )
        .unwrap();

    assert!(
        !pass_complete,
        "an unresolved queue entry withholds completion"
    );
    assert!(!first_cache.exists());
    assert!(
        !later_cache.exists(),
        "unrelated closed caches still make progress"
    );
    assert!(blocker.join("keep").exists(), "a live root stays untouched");
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
            .unwrap()
            .as_deref(),
        Some(blocker.to_str().unwrap()),
        "the unresolved path is preserved for later revalidation"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("3"),
        "the worker must not advance generation on an incomplete cache lap"
    );
    let blocked: serde_json::Value = serde_json::from_str(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_BLOCKED_PATHS_KEY)
            .unwrap()
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert!(blocked.as_array().unwrap().len() <= ARTIFACT_SWEEP_BLOCKED_DIAGNOSTICS_MAX);
    assert!(
        blocked
            .as_array()
            .unwrap()
            .iter()
            .any(|item| { item["reason"] == "live_session" && item["path"].is_string() })
    );
    assert!(test_worker_retry_pending(&mut broker, now_ms()).unwrap());
}

#[test]
fn an_incomplete_large_worktree_does_not_starve_later_closed_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
    git(root, &["add", "README.md", ".gitignore"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();

    let mut make_closed = |label: &str| {
        let session = broker.start_worktree(label, None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        std::fs::write(worktree.join("landed.txt"), format!("{label}\n")).unwrap();
        git(&worktree, &["add", "landed.txt"]);
        git(&worktree, &["commit", "-qm", label]);
        aethyme_testkit::land_as_pull_request(
            broker.main_root(),
            &session.branch,
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        assert!(
            broker
                .finish_with_options(
                    session.id,
                    crate::FinishOptions {
                        keep_worktree: true,
                    },
                )
                .unwrap()
                .closed
        );
        let cache = worktree.join("target");
        std::fs::create_dir_all(cache.join("debug")).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
        (session.id, worktree, cache)
    };

    let (large_id, large_worktree, large_cache) = make_closed("large first session");
    for index in 0..32 {
        std::fs::create_dir(large_worktree.join(format!("unclassified-{index:02}"))).unwrap();
    }
    let (later_id, later_worktree, later_cache) = make_closed("later session");
    assert!(large_id < later_id);
    assert!(large_cache.is_dir());
    assert!(later_cache.is_dir());
    let later_session = broker.store().session(later_id).unwrap();
    assert!(broker.is_broker_owned_worktree(&later_session, &later_worktree));
    assert!(
        broker
            .is_broker_owned_worktree_checked(&later_session, &later_worktree)
            .unwrap()
    );
    assert!(
        !broker
            .is_broker_owned_worktree_checked(&later_session, root)
            .unwrap()
    );
    let expired_ownership = {
        let _deadline = crate::git::limit_git_until(Instant::now() - Duration::from_millis(1));
        broker.is_broker_owned_worktree_checked(&later_session, &later_worktree)
    };
    assert!(matches!(
        expired_ownership,
        Err(crate::GitError::TimedOut { .. })
    ));
    let later_checkout = GitRepo::discover(&later_worktree).unwrap();
    assert!(later_checkout.path_is_ignored_checked("target").unwrap());

    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();
    let policy = load_retention_policy(root).unwrap();
    let (outcome, _) = broker
        .sweep_artifacts_autonomously_with_test_discovery_budget(
            &policy,
            ArtifactSweepScope::AutomaticContinuation,
            16,
        )
        .unwrap();

    assert!(
        !outcome.complete,
        "the bounded first worktree remains an explicit incomplete pass"
    );
    let cursor = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
        .unwrap();
    let expected_cursor = later_id.to_string();
    assert_eq!(
        cursor.as_deref(),
        Some(expected_cursor.as_str()),
        "the incomplete first worktree must not prevent visiting the later session"
    );
    assert!(
        !later_cache.exists(),
        "later closed sessions still get scanned after an earlier worktree exceeds the entry budget; reclaimed={}, cursor={cursor:?}",
        outcome.directories_reclaimed
    );
}
