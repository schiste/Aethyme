//! What opening a broker resumes, runs and refuses.

use super::*;
use crate::disk_headroom::SweepUrgency;

#[test]
fn cleanup_resolve_open_resumes_a_confirmed_gc_journal_without_starting_maintenance() {
    let (_temporary, root, storage, journal_path) = repository_with_pending_gc_journal();
    ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow_mut().clear());

    let _broker = Broker::open_for_cleanup_resolve_with_options(&root, storage.options())
        .expect("cleanup resolve keeps the ordinary writable broker open");

    assert!(
        !journal_path.exists(),
        "a confirmed GC journal must still resume during cleanup-resolve open"
    );
    assert_eq!(
        ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow().clone()),
        Vec::<bool>::new(),
        "cleanup-resolve open must not admit the unrelated artifact-sweep worker"
    );
}

#[test]
fn normal_open_still_resumes_confirmed_gc_journals_and_runs_startup_maintenance() {
    let (_temporary, root, storage, journal_path) = repository_with_pending_gc_journal();
    ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow_mut().clear());

    let _broker = storage
        .open(&root)
        .expect("normal writable open retains its startup maintenance");

    assert!(
        !journal_path.exists(),
        "normal open must continue resuming confirmed GC journals"
    );
    assert_eq!(
        ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow().clone()),
        vec![false],
        "normal open must retain its artifact-sweep worker admission"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn an_open_broker_keeps_recovery_pending_when_explicit_cache_parent_disappears() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nartifact_sweep_budget_ms = 5000\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let cache_root_override = storage.root().join("cache-owner").join("preparation-cache");
    let cache_parent = cache_root_override.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&cache_root_override).unwrap();
    let options = storage
        .options()
        .with_preparation_cache_root(cache_root_override.clone());
    let mut first = Broker::open_with_options(&root, options).unwrap();
    let cache_namespace = first
        .storage_context()
        .preparation_cache_root()
        .expect("test storage has a captured preparation-cache root")
        .expect("captured cache root exists");
    assert_eq!(
        cache_namespace.parent(),
        Some(cache_root_override.as_path())
    );
    std::fs::create_dir_all(&cache_namespace).unwrap();
    for key in [
        ARTIFACT_SWEEP_STAMP_KEY,
        ARTIFACT_SWEEP_PROGRESS_KEY,
        ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY,
        ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY,
        ARTIFACT_SWEEP_RETRY_AFTER_KEY,
    ] {
        first.store().meta_set(key, "").unwrap();
    }
    let namespace = first.ensure_artifact_sweep_namespace().unwrap();
    let requested_key =
        scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY);
    let completed_key =
        scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY);
    first
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
        .unwrap();
    first
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
        .unwrap();
    std::fs::remove_dir_all(&cache_parent).unwrap();

    first.resume_gc_maintenance().unwrap();
    let requested = first
        .store()
        .meta_get(&requested_key)
        .unwrap()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    let completed = first
        .store()
        .meta_get(&completed_key)
        .unwrap()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    assert!(
        requested > completed,
        "unknown cache location must leave its durable recovery request pending"
    );
    assert!(
        !cache_parent.exists(),
        "maintenance must not recreate a missing cache-owner directory"
    );
    assert!(
        storage.root().is_dir(),
        "removing the cache owner must not remove the TestStorage owner"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn fresh_open_refuses_a_missing_explicit_cache_root_without_recreating_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let cache_root_override = storage.root().join("cache-owner").join("preparation-cache");
    let cache_parent = cache_root_override.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&cache_root_override).unwrap();
    let options = storage
        .options()
        .with_preparation_cache_root(cache_root_override.clone());
    let first = Broker::open_with_options(&root, options).unwrap();
    let cache_namespace = first
        .storage_context()
        .preparation_cache_root()
        .expect("test storage has a captured preparation-cache root")
        .expect("captured cache root exists");
    assert_eq!(
        cache_namespace.parent(),
        Some(cache_root_override.as_path())
    );
    drop(first);
    std::fs::remove_dir_all(&cache_parent).unwrap();

    let error = match Broker::open_with_options(
        &root,
        storage
            .options()
            .with_preparation_cache_root(cache_root_override.clone()),
    ) {
        Ok(_) => panic!("a fresh open must refuse a missing explicit cache root"),
        Err(error) => error,
    };
    assert!(
        matches!(&error, crate::BrokerOpError::InvalidStorageContext { .. }),
        "fresh open returned an unexpected error: {error:?}"
    );
    assert!(
        !cache_root_override.exists(),
        "fresh open must not recreate a missing explicit cache root"
    );
    assert!(
        storage.root().is_dir(),
        "removing the cache owner must not remove the TestStorage owner"
    );
}

/// On a repository with hundreds of retained worktrees the build-output
/// walk ran for minutes inside `doctor` (#460). A health check stops at
/// its budget and counts what it did not scan; a complete scan still
/// finds the cache.
#[test]
fn a_health_check_counts_worktrees_it_had_no_budget_to_scan() {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(tmp.path().join("README.md"), "fixture\n").unwrap();
    std::fs::write(tmp.path().join(".gitignore"), "/.aethyme/\n").unwrap();
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "init"]);
    std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
    std::fs::write(
        tmp.path().join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 30\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    std::fs::write(tmp.path().join(".git/info/exclude"), "target/\n").unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(tmp.path()).unwrap();
    let session = broker.start_worktree("retained build", None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    std::fs::write(worktree.join("done.txt"), "done\n").unwrap();
    git(&worktree, &["add", "done.txt"]);
    git(&worktree, &["commit", "-qm", "done"]);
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

    let policy = load_retention_policy(broker.main_root()).unwrap();
    let cleanup = broker.cleanup_plan_recorded().unwrap();
    let sessions = broker
        .store()
        .cleaned_sessions()
        .unwrap()
        .into_iter()
        .map(|session| (session.id, session))
        .collect::<BTreeMap<_, _>>();
    let scan = |budget| {
        broker.artifact_candidates_within(
            now_ms(),
            &policy,
            &cleanup.worktrees,
            &sessions,
            ArtifactExclusions {
                already_removed: &[],
                live_worktrees: &[],
            },
            crate::SizeScan::Recorded,
            budget,
            None,
        )
    };

    let complete = scan(None);
    assert_eq!(complete.not_scanned, 0);
    assert_eq!(complete.candidates.len(), 1);
    assert_eq!(complete.candidates[0].relative_dir, "target");
    assert!(
        complete.declined.is_empty(),
        "a recorded pass reports no declined directories"
    );

    let bounded = scan(Some(std::time::Duration::ZERO));
    assert_eq!(bounded.not_scanned, 1);
    assert!(bounded.candidates.is_empty());
}

/// A broker open runs before every command and every hook call, so its
/// share of the sweep is small and fixed. Disk pressure used to multiply
/// it to a minute per command.
#[test]
fn a_broker_open_never_spends_more_than_the_inline_cap_even_under_pressure() {
    for urgency in [SweepUrgency::Routine, SweepUrgency::Pressured] {
        assert_eq!(
            artifact_sweep_budget_ms(5_000, ArtifactSweepScope::Inline, urgency),
            INLINE_ARTIFACT_SWEEP_BUDGET_MS,
            "{urgency:?}"
        );
        assert_eq!(
            artifact_sweep_budget_ms(60_000, ArtifactSweepScope::Inline, urgency),
            INLINE_ARTIFACT_SWEEP_BUDGET_MS,
            "{urgency:?}"
        );
    }
    // A policy budget below the cap is honoured as given.
    assert_eq!(
        artifact_sweep_budget_ms(100, ArtifactSweepScope::Inline, SweepUrgency::Pressured),
        100
    );
    assert!(!scope_runs_checkout_cleanup(
        ArtifactSweepScope::AutomaticContinuation
    ));
    assert!(!scope_runs_checkout_cleanup(
        ArtifactSweepScope::FinishDrain
    ));
    assert!(scope_runs_checkout_cleanup(ArtifactSweepScope::Drain));
    assert!(!scope_runs_checkout_cleanup(
        ArtifactSweepScope::ClosedSession(1)
    ));
}

#[test]
fn writable_open_inline_spacing_uses_the_shortest_cadence() {
    use crate::disk_headroom::SweepUrgency::{Pressured, Routine};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["commit", "--allow-empty", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let policy = load_retention_policy(root).unwrap();
    let now = now_ms();
    for (key, window) in [
        (
            ARTIFACT_SWEEP_STAMP_KEY,
            i64::from(policy.artifact_sweep_interval_hours) * 3_600_000,
        ),
        (ARTIFACT_SWEEP_PROGRESS_KEY, INLINE_PARTIAL_PASS_SPACING_MS),
    ] {
        let threshold = now - window / Pressured.interval_divisor();
        broker
            .artifact_sweep_meta_set(key, &(threshold + 1).to_string())
            .unwrap();
        assert!(
            broker
                .inline_artifact_sweep_is_spaced(&policy, now, Pressured)
                .unwrap()
        );

        broker
            .artifact_sweep_meta_set(key, &threshold.to_string())
            .unwrap();
        assert!(
            !broker
                .inline_artifact_sweep_is_spaced(&policy, now, Pressured)
                .unwrap()
        );
        assert!(
            broker
                .inline_artifact_sweep_is_spaced(&policy, now, Routine)
                .unwrap()
        );

        broker.artifact_sweep_meta_set(key, "0").unwrap();
    }
    assert!(
        !broker
            .inline_artifact_sweep_is_spaced(&policy, now, Pressured)
            .unwrap()
    );
}
