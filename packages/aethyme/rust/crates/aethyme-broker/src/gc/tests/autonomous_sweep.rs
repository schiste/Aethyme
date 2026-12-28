//! The sweep a command starts on its own.

use super::*;

#[test]
fn finish_drains_artifacts_without_running_whole_checkout_cleanup() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", ".gitignore", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    git(&root, &["remote", "add", "origin", "."]);
    git(
        &root,
        &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
    );
    git(&root, &["remote", "set-head", "origin", "main"]);
    git(&root, &["rev-parse", "refs/remotes/origin/HEAD"]);

    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = true\n",
    )
    .unwrap();
    // Use the minimum valid retention age; the later origin-containment
    // proof makes this just-closed checkout eligible immediately.
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let abandoned = broker
        .start_worktree("unrepresented artifact fixture", None)
        .unwrap();
    let abandoned_worktree = PathBuf::from(&abandoned.worktree_path);
    std::fs::write(abandoned_worktree.join("unrepresented.txt"), "local\n").unwrap();
    git(&abandoned_worktree, &["add", "unrepresented.txt"]);
    git(&abandoned_worktree, &["commit", "-qm", "unrepresented"]);
    // This deliberately closed cache owner has an unrepresented commit,
    // so it must stay out of whole-checkout cleanup. The public finish
    // path rejects that state before its --abandon-unpushed check; use the
    // low-level close API to create the closed owner this sweep fixture
    // needs. No explicit paths were leased, and low-level close leaves
    // active leases in place, so assert this fixture is lease-free.
    broker
        .close_abandoning_unpushed(abandoned.id, "fixture backlog owner")
        .unwrap();
    let abandoned_status = broker.store().session(abandoned.id).unwrap().status;
    assert_eq!(
        abandoned_status,
        crate::SessionStatus::Closed,
        "the backlog owner must already be closed before its cache is seeded"
    );
    assert!(
        abandoned_worktree.join("README.md").is_file(),
        "low-level close must retain the checkout for this fixture"
    );
    assert!(
        broker
            .store()
            .active_leases()
            .unwrap()
            .iter()
            .all(|lease| lease.session_id != abandoned.id),
        "the fixture must not leave active leases on a low-level-closed session"
    );

    let cache = abandoned_worktree.join("target");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
    std::fs::write(cache.join("payload"), b"interrupted artifact backlog").unwrap();
    let cache_key = cache.canonicalize().unwrap().to_string_lossy().into_owned();

    let current = broker
        .start_worktree("retained finish fixture", None)
        .unwrap();
    let current_worktree = PathBuf::from(&current.worktree_path);
    git(
        &current_worktree,
        &[
            "merge-base",
            "--is-ancestor",
            "HEAD",
            "refs/remotes/origin/main",
        ],
    );
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &cache_key)
        .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_PROGRESS_KEY, "1")
        .unwrap();
    let queued_paths = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
        .unwrap();
    assert_eq!(
        decode_interrupted_paths(queued_paths.as_deref()).unwrap(),
        vec![cache_key.clone()]
    );
    assert!(cache.join("CACHEDIR.TAG").is_file());
    std::fs::remove_file(cache.join("CACHEDIR.TAG")).unwrap();
    assert!(!cache.join("CACHEDIR.TAG").exists());
    assert!(cache.join("payload").is_file());
    assert!(broker.artifact_sweep_backlog_pending().unwrap());

    let report = broker
        .finish_with_options(
            current.id,
            crate::FinishOptions {
                keep_worktree: true,
            },
        )
        .unwrap();
    assert!(
        report.closed,
        "finish should close the represented current session: status={:?}, unsubmitted_commits={}, warnings={:?}, next_commands={:?}",
        report.status, report.unsubmitted_commits, report.warnings, report.next_commands
    );
    assert!(
        report.cleanup.kept,
        "finish should keep the current checkout: status={:?}, warnings={:?}",
        report.status, report.warnings
    );
    assert!(
        !report.cleanup.worktree_removed,
        "finish removed the current checkout: status={:?}, warnings={:?}",
        report.status, report.warnings
    );
    assert!(current_worktree.join("README.md").is_file());
    assert!(
        abandoned_worktree.join("README.md").is_file(),
        "finish must not clean up the whole unrepresented cache-owner checkout"
    );
    assert!(
        abandoned_worktree.join("unrepresented.txt").is_file(),
        "finish must preserve the unrepresented commit that excludes this checkout from cleanup"
    );
    assert!(
        !cache.exists(),
        "finish should drain the pending cache backlog"
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("continued the build-artifact sweep"))
    );
    assert!(
        decode_interrupted_paths(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref()
        )
        .unwrap()
        .is_empty()
    );
    let plan = broker.auto_cleanup_plan_now(None).unwrap().unwrap();
    let selected = plan.selected_worktrees();
    assert!(
        selected.contains(&current_worktree.to_string_lossy().into_owned()),
        "the retained checkout must remain eligible under explicit auto_remove=true"
    );
    assert!(
        !selected.contains(&abandoned_worktree.to_string_lossy().into_owned()),
        "the unrepresented cache owner must remain ineligible for whole-checkout cleanup"
    );
}

#[test]
fn strict_policy_blocks_real_autonomous_artifact_sweep_until_disabled() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", ".gitignore", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    git(&root, &["remote", "add", "origin", "."]);
    git(
        &root,
        &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
    );
    git(&root, &["remote", "set-head", "origin", "main"]);
    git(&root, &["rev-parse", "refs/remotes/origin/HEAD"]);

    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nstrict = true\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let abandoned = broker
        .start_worktree("strict artifact sweep fixture", None)
        .unwrap();
    let worktree = PathBuf::from(&abandoned.worktree_path);
    std::fs::write(worktree.join("unrepresented.txt"), "local\n").unwrap();
    git(&worktree, &["add", "unrepresented.txt"]);
    git(&worktree, &["commit", "-qm", "unrepresented"]);
    broker
        .close_abandoning_unpushed(abandoned.id, "fixture backlog owner")
        .unwrap();

    let cache = worktree.join("target");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
    std::fs::write(cache.join("payload"), b"known ignored cache").unwrap();
    assert!(cache.join("CACHEDIR.TAG").is_file());

    let disposable = broker
        .start_worktree("ignored-free closed checkout", None)
        .unwrap();
    let disposable_worktree = PathBuf::from(&disposable.worktree_path);
    broker.close(disposable.id).unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_STAMP_KEY, &now_ms().to_string())
        .unwrap();
    let policy = load_retention_policy(&root).unwrap();
    let skipped = broker
        .sweep_artifacts_autonomously(&policy, ArtifactSweepScope::Inline)
        .unwrap();
    assert!(
        skipped.auto_cleanup.is_none(),
        "strict inline mode must preserve the normal cadence"
    );
    assert!(disposable_worktree.exists());
    assert!(cache.join("payload").exists());
    let strict_report = broker.gc_sweep_artifacts().unwrap();
    assert!(
        !disposable_worktree.exists(),
        "strict mode must still remove an eligible ignored-free checkout: {strict_report:#?}"
    );
    assert!(strict_report.auto_cleanup.as_ref().is_some_and(|report| {
        report
            .removed
            .iter()
            .any(|removed| removed.sessions.contains(&disposable.id))
    }));
    assert_eq!(
        strict_report.directories_reclaimed, 0,
        "strict policy must suppress the real autonomous artifact sweep"
    );
    assert!(cache.join("payload").is_file());
    assert!(worktree.join("unrepresented.txt").is_file());
    assert!(worktree.join("README.md").is_file());

    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nstrict = false\n",
    )
    .unwrap();
    let disposable_report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(
        disposable_report.directories_reclaimed, 1,
        "the same eligible ignored target should be reclaimed after strict is disabled"
    );
    assert!(!cache.exists());
    assert!(
        worktree.join("unrepresented.txt").is_file(),
        "artifact reclamation must leave the checkout protected by its unrepresented commit"
    );
    assert!(worktree.join("README.md").is_file());
}

#[test]
fn automatic_continuation_pass_records_its_step_spans() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", ".gitignore", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    git(&root, &["remote", "add", "origin", "."]);
    git(
        &root,
        &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
    );
    git(&root, &["remote", "set-head", "origin", "main"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let session = broker.start_worktree("span fixture", None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    broker.close(session.id).unwrap();
    let cache = worktree.join("target");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
    std::fs::write(cache.join("payload"), b"cache").unwrap();
    let policy = load_retention_policy(&root).unwrap();

    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    broker
        .sweep_artifacts_autonomously(&policy, ArtifactSweepScope::AutomaticContinuation)
        .unwrap();
    drop(installed);

    let counts = recorder.totals().1;
    for name in [
        "artifact_sweep_cache_bindings",
        "artifact_sweep_cache_recovery",
        "artifact_sweep_session_page",
        "artifact_sweep_sessions_visited",
        "artifact_sweep_ownership_proof",
        "artifact_sweep_git_discover",
        "artifact_sweep_artifact_walk",
        "artifact_sweep_git_ignore_check",
    ] {
        assert!(
            counts.get(name).is_some_and(|count| *count > 0),
            "{name} was not recorded: {counts:?}"
        );
    }
}

#[test]
fn inline_partial_cache_removal_respects_spacing_and_resumes_afterward() {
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

    let session = broker
        .start_worktree("partial cache fixture", None)
        .unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    std::fs::write(worktree.join("landed.txt"), "landed\n").unwrap();
    git(&worktree, &["add", "landed.txt"]);
    git(&worktree, &["commit", "-qm", "landed"]);
    // Land it on the local default branch: this fixture has no remote,
    // and the sweep below must see the same repository it always has.
    git(root, &["merge", "-q", "--ff-only", &session.branch]);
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
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
    std::fs::write(cache.join("first"), b"first").unwrap();
    std::fs::write(cache.join("second"), b"second").unwrap();
    let cache_key = cache.canonicalize().unwrap().to_string_lossy().into_owned();

    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();
    let policy = load_retention_policy(root).unwrap();
    let (partial, entries_reclaimed) = {
        let _interrupt_after_first_unlink =
            ArtifactSweepTestMutationInterrupt::after_first_unlink(&cache);
        broker
            .sweep_artifacts_autonomously_with_test_deadlines(
                &policy,
                ArtifactSweepScope::Inline,
                Instant::now() + Duration::from_secs(30),
                Instant::now() + Duration::from_secs(30),
            )
            .unwrap()
    };
    assert!(
        !partial.complete,
        "an interrupted removal is not a full lap"
    );
    assert_eq!(entries_reclaimed, 1);
    assert!(cache.join("CACHEDIR.TAG").is_file(), "the witness remains");
    let queued = decode_interrupted_paths(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
            .unwrap()
            .as_deref(),
    )
    .unwrap();
    assert_eq!(queued, vec![cache_key.clone()]);
    let partial_stamp = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_PROGRESS_KEY)
        .unwrap()
        .expect("the incomplete inline pass records its spacing stamp");
    assert_ne!(partial_stamp, "0");

    let entries_after_partial = std::fs::read_dir(&cache).unwrap().count();
    assert_eq!(entries_after_partial, 2);
    assert!(cache.join("first").exists() || cache.join("second").exists());
    let (_, spaced_entries) = broker
        .sweep_artifacts_autonomously_with_test_deadlines(
            &policy,
            ArtifactSweepScope::Inline,
            Instant::now() + Duration::from_secs(30),
            Instant::now() + Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(spaced_entries, 0, "spacing prevents an immediate retry");
    assert_eq!(
        std::fs::read_dir(&cache).unwrap().count(),
        entries_after_partial,
        "the queued cache is untouched inside the spacing interval"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
            .unwrap()
            .as_deref(),
        Some(cache_key.as_str()),
        "the partial path remains queued while the retry is spaced"
    );

    // Advance only the persisted schedule marker; the per-unlink hook
    // forced the partial deletion deterministically without sleeping.
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_PROGRESS_KEY, "0")
        .unwrap();
    let (resumed, resumed_entries) = broker
        .sweep_artifacts_autonomously_with_test_deadlines(
            &policy,
            ArtifactSweepScope::Inline,
            Instant::now() + Duration::from_secs(30),
            Instant::now() + Duration::from_secs(30),
        )
        .unwrap();
    assert!(resumed.complete, "the eligible retry finishes the cache");
    assert!(resumed_entries > 0);
    assert!(!cache.exists());
    assert!(
        worktree.join("landed.txt").is_file(),
        "the checkout remains"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
            .unwrap()
            .as_deref(),
        Some(""),
        "completion clears the durable interrupted-path queue"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_PROGRESS_KEY)
            .unwrap()
            .as_deref(),
        Some("0")
    );
}

#[test]
fn an_automatic_recovery_request_advances_its_durable_generation() {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(tmp.path().join("README.md"), "fixture\n").unwrap();
    git(tmp.path(), &["add", "README.md"]);
    git(tmp.path(), &["commit", "-qm", "init"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(tmp.path()).unwrap();

    let prior_generation = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
        .unwrap()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    broker.persist_artifact_sweep_recovery_request().unwrap();
    assert!(broker.artifact_sweep_recovery_requested().unwrap());
    let first = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
        .unwrap();
    let first_generation = first.as_ref().unwrap().parse::<i64>().unwrap();
    assert!(
        first_generation > prior_generation,
        "a fresh request advances any generation produced during startup"
    );
    broker.persist_artifact_sweep_recovery_request().unwrap();
    let second = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
        .unwrap();
    let second_generation = second.unwrap().parse::<i64>().unwrap();
    assert!(
        second_generation > first_generation,
        "a later pressure request must not be erased by a worker finishing an older lap"
    );
}
