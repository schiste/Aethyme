//! The lane that compacts closed checkouts.

use super::*;

#[test]
fn compact_batch_visits_multiple_candidates_without_another_worker() {
    let mut seen = Vec::new();
    let complete = run_compact_checkout_candidates(
        &[10, 11, 12],
        || AUTO_COMPACT_CHECKOUT_WORKER_RESERVE,
        |id| {
            seen.push(*id);
            Ok::<_, ()>(())
        },
    )
    .unwrap();
    assert!(complete);
    assert_eq!(seen, vec![10, 11, 12]);
}

#[test]
fn compact_batch_preserves_archive_reserve_before_each_attempt() {
    let remaining = std::cell::Cell::new(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE);
    let mut seen = Vec::new();
    let complete = run_compact_checkout_candidates(
        &[10, 11, 12],
        || remaining.get(),
        |id| {
            seen.push(*id);
            remaining
                .set(crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET - Duration::from_nanos(1));
            Ok::<_, ()>(())
        },
    )
    .unwrap();
    assert!(!complete);
    assert_eq!(seen, vec![10]);
    let complete = run_compact_checkout_candidates(
        &[11],
        || Duration::ZERO,
        |_| -> Result<(), ()> { panic!("expired reserve must not dispatch an attempt") },
    )
    .unwrap();
    assert!(!complete);
}

#[test]
fn compact_batch_stops_on_store_error_and_bounds_candidate_count() {
    let mut seen = Vec::new();
    let error = run_compact_checkout_candidates(
        &[10, 11],
        || AUTO_COMPACT_CHECKOUT_WORKER_RESERVE,
        |id| {
            seen.push(*id);
            Err("database unavailable")
        },
    );
    assert_eq!(error, Err("database unavailable"));
    assert_eq!(seen, vec![10]);
    let candidates = (0..AUTO_COMPACT_CHECKOUT_BATCH_SIZE + 3).collect::<Vec<_>>();
    let mut seen = Vec::new();
    run_compact_checkout_candidates(
        &candidates,
        || AUTO_COMPACT_CHECKOUT_WORKER_RESERVE,
        |id| {
            seen.push(*id);
            Ok::<_, ()>(())
        },
    )
    .unwrap();
    assert_eq!(seen, candidates[..AUTO_COMPACT_CHECKOUT_BATCH_SIZE]);
}

/// A paced cache pass used to hold the GC lock for the whole cache lane
/// (minutes), locking checkout removal out; each pass now ends within a
/// slice and gives the lock back.
#[test]
fn a_worker_cache_pass_holds_the_gc_lock_for_at_most_one_slice() {
    assert_eq!(
        artifact_worker_cache_pass_budget(Some(Duration::from_secs(240))),
        ARTIFACT_WORKER_CACHE_PASS_SLICE
    );
    assert_eq!(
        artifact_worker_cache_pass_budget(Some(Duration::from_secs(4))),
        Duration::from_secs(4)
    );
    assert_eq!(
        artifact_worker_cache_pass_budget(None),
        ARTIFACT_WORKER_CACHE_PASS_SLICE
    );
}

#[test]
fn compact_worker_has_separate_reserve_and_due_admission() {
    assert_eq!(
        artifact_worker_cache_lane_duration(false, false, false),
        ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE)
    );
    assert_eq!(
        artifact_worker_cache_lane_duration(true, false, false),
        ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(
            AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE.saturating_add(SESSION_RETIREMENT_WORKER_RESERVE)
        )
    );
    assert_eq!(
        artifact_worker_cache_lane_duration(false, true, false),
        ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(
            AUTO_COMPACT_CHECKOUT_WORKER_RESERVE.saturating_add(SESSION_RETIREMENT_WORKER_RESERVE)
        )
    );
    assert_eq!(
        artifact_worker_cache_lane_duration(true, true, false),
        ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(
            AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
                .saturating_add(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
                .saturating_add(SESSION_RETIREMENT_WORKER_RESERVE)
        )
    );
    assert_eq!(
        artifact_worker_cache_lane_duration(false, false, true),
        ARTIFACT_SWEEP_WORKER_MAX_DURATION
            .saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE.saturating_mul(2))
    );
    assert_eq!(
        artifact_worker_cache_lane_duration(true, true, true),
        ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(
            AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
                .saturating_add(SESSION_RETIREMENT_WORKER_RESERVE)
                .saturating_add(SESSION_RETIREMENT_WORKER_RESERVE)
                .saturating_add(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
        )
    );
    // Consume the full cache grant plus ordinary handoff time, then feed
    // that remaining budget into the compact-lane admission decision.
    let normal_handoff_overhead = Duration::from_secs(5);
    let compact_only_cache_budget = artifact_worker_cache_lane_duration(false, true, false);
    let compact_only_remaining = ARTIFACT_SWEEP_WORKER_MAX_DURATION
        .saturating_sub(compact_only_cache_budget.saturating_add(normal_handoff_overhead));
    assert_eq!(compact_only_cache_budget, Duration::from_secs(180));
    assert_eq!(compact_only_remaining, Duration::from_secs(115));
    assert_eq!(
        compact_checkout_worker_pass_budget(compact_only_remaining, false),
        Some(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
    );
    assert_eq!(
        compact_checkout_worker_pass_budget(
            AUTO_COMPACT_CHECKOUT_WORKER_ADMISSION_MINIMUM - Duration::from_nanos(1),
            false,
        ),
        None
    );
    assert_eq!(
        compact_checkout_worker_pass_budget(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE, false),
        Some(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
    );

    let both_due_cache_budget = artifact_worker_cache_lane_duration(true, true, false);
    let both_due_remaining = ARTIFACT_SWEEP_WORKER_MAX_DURATION
        .saturating_sub(both_due_cache_budget.saturating_add(normal_handoff_overhead));
    let both_due_compact_budget =
        compact_checkout_worker_pass_budget(both_due_remaining, true).unwrap();
    assert_eq!(both_due_cache_budget, Duration::from_secs(120));
    assert_eq!(both_due_compact_budget, Duration::from_secs(90));
    assert_eq!(
        both_due_remaining.saturating_sub(both_due_compact_budget),
        Duration::from_secs(85)
    );
    assert_eq!(
        compact_checkout_worker_pass_budget(
            AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
                .saturating_add(AUTO_COMPACT_CHECKOUT_WORKER_ADMISSION_MINIMUM)
                .saturating_sub(Duration::from_nanos(1)),
            true,
        ),
        None
    );
    assert!(!compact_checkout_pending_is_due(
        true,
        Some(101),
        Some(200),
        100
    ));
    assert!(compact_checkout_pending_is_due(
        true,
        Some(99),
        Some(200),
        100
    ));
    assert!(compact_checkout_pending_is_due(false, None, Some(100), 100));
    assert!(!compact_checkout_pending_is_due(
        false,
        None,
        Some(101),
        100
    ));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn compact_missing_checkout_reports_reason_and_keeps_request_pending() {
    let (_temporary, _storage, mut broker, _root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "missing compact checkout");
    broker
        .store()
        .request_closed_spawned_checkout_compactions(&[session_id], 0, now_ms())
        .unwrap();
    std::fs::remove_dir_all(&worktree).unwrap();

    broker
        .auto_compact_checkout_candidate(session_id, Instant::now() + Duration::from_secs(30))
        .unwrap();

    let expected_status =
        format!("compact_checkout_cohort_unavailable session={session_id} reason=checkout_missing");
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            .unwrap()
            .as_deref(),
        Some(expected_status.as_str())
    );
    assert!(
        broker
            .store()
            .next_pending_checkout_compaction_at()
            .unwrap()
            .is_some(),
        "a missing closed checkout must remain pending until safe terminal reconciliation"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn compact_pass_removes_two_checkouts_with_fresh_cohorts_and_valid_archives() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (first, first_path, _) = closed_artifact_cache(&mut broker, "compact batch first");
    let (second, second_path, _) = closed_artifact_cache(&mut broker, "compact batch second");
    for (path, payload) in [
        (&first_path, "first unique work"),
        (&second_path, "second unique work"),
    ] {
        std::fs::write(path.join("unique-commit.txt"), payload).unwrap();
        git(path, &["add", "unique-commit.txt"]);
        git(path, &["commit", "-qm", "preserved batch work"]);
        std::fs::write(path.join("recover-me.txt"), payload).unwrap();
    }
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = true\nstrict = false\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\ncompact_closed_worktrees = true\nclosed_worktree_grace_hours = 360\nauto_cleanup_worktrees_on_finish = false\nartifact_sweep_budget_ms = 0\n",
    ).unwrap();
    assert_eq!(
        broker
            .store()
            .request_closed_spawned_checkout_compactions(&[first, second], 360, now_ms(),)
            .unwrap(),
        2
    );
    assert_eq!(
        broker
            .store()
            .due_checkout_cleanup_compactions(now_ms(), 8)
            .unwrap(),
        vec![first, second]
    );

    broker
        .auto_compact_checkout_recovery_pass(Instant::now() + AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
        .unwrap();

    assert!(
        !first_path.exists(),
        "first native checkout must be retired"
    );
    assert!(
        !second_path.exists(),
        "second proof must refresh after the first removal dirties the alias index"
    );
    assert!(
        broker
            .store()
            .due_checkout_cleanup_compactions(now_ms(), 8)
            .unwrap()
            .is_empty()
    );
    let archives = broker.recovery_archives().unwrap();
    assert!(archives.unowned.is_empty(), "{:?}", archives.unowned);
    assert_eq!(archives.owned.len(), 2);
    for id in [first, second] {
        let archive = archives.owned.iter().find(|a| a.session_id == id).unwrap();
        assert!(
            archive.holds_uncommitted,
            "untracked work must remain recoverable"
        );
        assert!(
            !archive.prerequisite_refs.is_empty(),
            "incremental archive roots must remain pinned"
        );
        assert!(archive.minimum_archive_retention_ms.unwrap() >= 15 * 24 * 60 * 60 * 1_000);
        for pin in &archive.prerequisite_refs {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["rev-parse", "--verify", &pin.ref_name])
                .output()
                .unwrap();
            assert!(output.status.success());
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                pin.object_id
            );
        }
    }
}

#[test]
fn foreground_sweep_reaches_worker_admission_for_compact_only_backlog() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    let config = root.join(crate::retention::BROKER_CONFIG_RELPATH);
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "[retention]\ncompact_closed_worktrees = true\n").unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    assert!(broker.reconcile_compact_checkout_backfill().unwrap());
    assert!(broker.compact_checkout_work_pending().unwrap());
    assert!(!broker.auto_checkout_cleanup_recovery_requested().unwrap());

    assert!(broker.compact_checkout_work_due(now_ms()).unwrap());
    assert!(!broker.artifact_sweep_backlog_pending().unwrap());
    ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow_mut().clear());
    let report = broker.gc_sweep_artifacts().unwrap();

    assert!(report.complete, "{report:?}");
    assert!(!broker.artifact_sweep_backlog_pending().unwrap());
    assert!(!broker.auto_checkout_cleanup_recovery_requested().unwrap());
    assert!(broker.compact_checkout_work_pending().unwrap());
    assert_eq!(
        ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow().clone()),
        vec![false],
        "a compact-only backlog must reach the real worker admission boundary"
    );
}

#[test]
fn compact_stock_backfill_is_queued_on_opt_in_and_resumes_its_generation() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    let config = root.join(crate::retention::BROKER_CONFIG_RELPATH);
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "[retention]\ncompact_closed_worktrees = false\n").unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    assert!(!broker.reconcile_compact_checkout_backfill().unwrap());
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)
            .unwrap(),
        None,
        "disabled policy does not queue a historical checkout scan"
    );

    std::fs::write(&config, "[retention]\ncompact_closed_worktrees = true\n").unwrap();
    assert!(broker.reconcile_compact_checkout_backfill().unwrap());
    let first_generation = broker
        .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_CURSOR_KEY)
            .unwrap()
            .as_deref(),
        Some("0")
    );
    broker
        .artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_CURSOR_KEY, "24")
        .unwrap();
    broker
        .artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY, "900")
        .unwrap();
    assert!(broker.reconcile_compact_checkout_backfill().unwrap());
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some(first_generation.as_str()),
        "an incomplete opt-in backfill resumes its existing generation"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_CURSOR_KEY)
            .unwrap()
            .as_deref(),
        Some("24")
    );

    std::fs::write(&config, "[retention]\ncompact_closed_worktrees = false\n").unwrap();
    assert!(!broker.reconcile_compact_checkout_backfill().unwrap());
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some(first_generation.as_str()),
        "opt-out pauses rather than erases pending work"
    );
    std::fs::write(&config, "[retention]\ncompact_closed_worktrees = true\n").unwrap();
    assert!(broker.reconcile_compact_checkout_backfill().unwrap());
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_CURSOR_KEY)
            .unwrap()
            .as_deref(),
        Some("24"),
        "re-enabling a pending generation resumes from its durable cursor"
    );

    broker
        .artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_COMPLETED_KEY, &first_generation)
        .unwrap();
    std::fs::write(&config, "[retention]\ncompact_closed_worktrees = false\n").unwrap();
    assert!(!broker.reconcile_compact_checkout_backfill().unwrap());
    std::fs::write(&config, "[retention]\ncompact_closed_worktrees = true\n").unwrap();
    assert!(broker.reconcile_compact_checkout_backfill().unwrap());
    let next_generation = broker
        .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)
        .unwrap()
        .unwrap();
    assert!(next_generation.parse::<i64>().unwrap() > first_generation.parse::<i64>().unwrap());
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_CURSOR_KEY)
            .unwrap()
            .as_deref(),
        Some("0"),
        "a completed backfill is restarted after a later opt-in edge"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY)
            .unwrap()
            .as_deref(),
        Some("")
    );
}
