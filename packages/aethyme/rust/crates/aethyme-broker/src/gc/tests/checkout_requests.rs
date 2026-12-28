//! Requests to clean whole checkouts and who completes them.

use super::*;

#[test]
fn whole_checkout_requests_require_an_inline_or_drain_deferral() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();

    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "9")
        .unwrap();
    assert!(
        !broker.auto_checkout_cleanup_recovery_requested().unwrap(),
        "a cache-only request does not create checkout-cleanup authority"
    );

    let deferred = crate::auto_cleanup::AutoCleanupReport {
        enabled: true,
        deferred: 1,
        ..crate::auto_cleanup::AutoCleanupReport::default()
    };
    for scope in [
        ArtifactSweepScope::FinishDrain,
        ArtifactSweepScope::AutomaticContinuation,
        ArtifactSweepScope::ClosedSession(7),
    ] {
        broker
            .persist_auto_checkout_cleanup_request(scope, &deferred)
            .unwrap();
        assert!(
            !broker.auto_checkout_cleanup_recovery_requested().unwrap(),
            "{scope:?} must not queue whole-checkout cleanup"
        );
    }
    broker
        .persist_auto_checkout_cleanup_request(
            ArtifactSweepScope::Inline,
            &crate::auto_cleanup::AutoCleanupReport {
                enabled: true,
                deferred: 0,
                ..crate::auto_cleanup::AutoCleanupReport::default()
            },
        )
        .unwrap();
    assert!(
        !broker.auto_checkout_cleanup_recovery_requested().unwrap(),
        "a pass with no deferred candidates must not queue cleanup"
    );
    broker
        .persist_auto_checkout_cleanup_request(
            ArtifactSweepScope::Inline,
            &crate::auto_cleanup::AutoCleanupReport {
                enabled: false,
                deferred: 1,
                ..crate::auto_cleanup::AutoCleanupReport::default()
            },
        )
        .unwrap();
    assert!(
        !broker.auto_checkout_cleanup_recovery_requested().unwrap(),
        "a disabled cleanup policy cannot create a worker request"
    );

    let deferred_retirement = crate::auto_cleanup::AutoCleanupReport {
        enabled: false,
        deferred: 1,
        retirement_deferred_reasons: vec![
            crate::auto_cleanup::SessionRetirementDeferredReason::MoreSessionsRemain {
                after_session_id: 3,
                high_water_session_id: 4,
            },
        ],
        ..crate::auto_cleanup::AutoCleanupReport::default()
    };
    for scope in [
        ArtifactSweepScope::FinishDrain,
        ArtifactSweepScope::AutomaticContinuation,
        ArtifactSweepScope::ClosedSession(7),
    ] {
        broker
            .persist_auto_checkout_cleanup_request(scope, &deferred_retirement)
            .unwrap();
        assert!(
            !broker.session_retirement_recovery_requested().unwrap(),
            "{scope:?} must not queue session retirement"
        );
    }
    broker
        .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Inline, &deferred_retirement)
        .unwrap();
    let (retirement_generation, _) = broker.session_retirement_request_state().unwrap();
    assert!(retirement_generation > 0);
    assert!(broker.session_retirement_recovery_requested().unwrap());
    assert!(!broker.auto_checkout_cleanup_recovery_requested().unwrap());
    let (raw, mut retirement_state) = broker.load_session_retirement_state().unwrap();
    retirement_state.completed_generation = retirement_generation;
    assert!(
        broker
            .store_session_retirement_state(raw.as_deref(), &retirement_state)
            .unwrap()
    );

    broker
        .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Drain, &deferred)
        .unwrap();
    let first_generation = broker
        .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
        .unwrap()
        .expect("ordinary deferrals persist a separate generation");
    assert!(broker.auto_checkout_cleanup_recovery_requested().unwrap());

    let retry_after = now_ms().saturating_add(60_000).to_string();
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY, &retry_after)
        .unwrap();
    broker
        .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Inline, &deferred)
        .unwrap();
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some(first_generation.as_str()),
        "an incomplete request remains idempotent"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY)
            .unwrap()
            .as_deref(),
        Some(retry_after.as_str()),
        "repeated deferral cannot bypass the lane backoff"
    );

    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, &first_generation)
        .unwrap();
    broker
        .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Drain, &deferred)
        .unwrap();
    let next_generation = broker
        .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
        .unwrap()
        .unwrap();
    assert!(next_generation.parse::<i64>().unwrap() > first_generation.parse::<i64>().unwrap());
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY)
            .unwrap()
            .as_deref(),
        Some(""),
        "a new request after completion clears only its own lane backoff"
    );
}

#[test]
fn checkout_worker_discovery_progress_survives_zero_removal_passes() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    let closed_at = now_ms();
    for index in 0..289 {
        let worktree = root.join(format!("retained-checkout-{index}"));
        std::fs::create_dir_all(&worktree).unwrap();
        connection
            .execute(
                "INSERT INTO sessions (worktree_path, branch, origin, status,
                     cleanup_state, closed_at, created_at, updated_at, last_activity_at)
                 VALUES (?1, ?2, 'adopted', 'cleaned', 'closed', ?3, ?3, ?3, ?3)",
                rusqlite::params![
                    worktree.to_string_lossy(),
                    format!("agent/history-{index}"),
                    closed_at,
                ],
            )
            .unwrap();
    }
    drop(connection);
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, "1")
        .unwrap();
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "0")
        .unwrap();
    let mut passes = 0;
    let mut removed = 0usize;
    broker
        .run_auto_checkout_cleanup_recovery_worker_loop(
            1,
            Some(AUTO_CHECKOUT_CLEANUP_WORKER_MAX_PASSES),
            Some(Duration::from_secs(60)),
            |broker, generation, remaining| {
                passes += 1;
                let Some(remaining) = remaining else {
                    return Ok(None);
                };
                let pass = broker
                    .auto_checkout_cleanup_recovery_pass(generation, Instant::now() + remaining)?;
                if let Some((report, _)) = &pass {
                    removed = removed.saturating_add(report.removed.len());
                }
                Ok(pass)
            },
        )
        .unwrap();
    assert!(
        passes > ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES,
        "discovery must continue beyond the old zero-removal backoff threshold"
    );
    assert!(
        passes > 8,
        "worker must continue past the former eight-pass worker limit"
    );
    assert_eq!(removed, 0, "the fixture must exercise discovery only");
    let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
    let group_count = broker
        .store()
        .cleanup_cohort_group_count(namespace, 0, i64::MAX)
        .unwrap();
    assert_eq!(group_count, 289, "the fixture must produce 289 groups");
    let group_cursor = broker
        .store()
        .meta_get("auto_cleanup.cursor")
        .unwrap()
        .expect("the production planner must persist its group cursor");
    let group_cursor: serde_json::Value = serde_json::from_str(&group_cursor).unwrap();
    let group_cursor_after = group_cursor["after_session_id"].as_i64().unwrap();
    let group_cursor_high_water = group_cursor["high_water_session_id"].as_i64().unwrap();
    assert!(
        group_cursor_high_water > 256,
        "the group page limit is 32, so this must cover more than eight pages"
    );
    assert_eq!(
        group_cursor_after, group_cursor_high_water,
        "the group cursor must reach the last of more than eight planner pages"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("1"),
        "the production cleanup planner must reach the end of all group pages"
    );
    let state = broker
        .store()
        .cleanup_cohort_scan_state(namespace)
        .unwrap()
        .unwrap();
    assert!(state.complete, "all history rows must be discovered");
    assert!(
        !broker
            .auto_checkout_cleanup_retry_pending(now_ms())
            .unwrap(),
        "actual discovery progress must not be treated as a stalled worker"
    );
}

/// A close that finds the GC lock held (the background worker holds it
/// for most of a run) is the expected case, not a failure: the wake
/// names the holder without waiting, the request stays in the close
/// outbox, and the holder's own reconcile (the running worker's, before
/// its requested-cleanup lane) queues it.
#[cfg(unix)]
#[test]
fn a_close_that_finds_the_gc_lock_held_leaves_its_request_for_the_holder() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    connection
        .execute(
            "INSERT INTO sessions (worktree_path, branch, origin, status, cleanup_state,
                 created_at, updated_at, last_activity_at, closed_at)
             VALUES (?1, 'agent/just-closed', 'spawned', 'cleaned', 'closed', 1, 1, 1, 1)",
            [root.join("just-closed").to_string_lossy().as_ref()],
        )
        .unwrap();
    let session_id = connection.last_insert_rowid();
    connection
        .execute(
            "INSERT INTO closed_checkout_cleanup_requests
                 (session_id, requested_at_ms, not_before_ms, last_progress_at_ms)
             VALUES (?1, 1, 1, 1)",
            [session_id],
        )
        .unwrap();
    drop(connection);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    // A live process (this one) holds the GC lock, as the worker does.
    std::fs::write(
        root.join(".aethyme/gc.lock"),
        format!("{}\n", std::process::id()),
    )
    .unwrap();
    let started = Instant::now();
    let wake = broker
        .request_checkout_cleanup_after_close(session_id)
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "a close never waits"
    );
    assert_eq!(
        wake,
        PostCloseCleanupWake::DeferredToHolder {
            pid: std::process::id().to_string()
        }
    );
    let generation = |broker: &mut Broker| {
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
            .unwrap()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0)
    };
    assert_eq!(
        generation(&mut broker),
        0,
        "no generation queued while the holder has the lock"
    );
    assert!(
        broker
            .store()
            .pending_checkout_cleanup_request(session_id)
            .unwrap()
            .is_some(),
        "the close outbox keeps the request"
    );

    // The holder releases the lock; its reconcile queues the request.
    std::fs::remove_file(root.join(".aethyme/gc.lock")).unwrap();
    broker.reconcile_checkout_cleanup_outbox().unwrap();
    assert!(generation(&mut broker) > 0);
    assert!(broker.auto_checkout_cleanup_recovery_requested().unwrap());
    assert_eq!(
        broker
            .request_checkout_cleanup_after_close(session_id)
            .unwrap(),
        PostCloseCleanupWake::Queued
    );
}

#[test]
fn stale_checkout_generation_cannot_run_or_complete_a_newer_request() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, "8")
        .unwrap();
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "3")
        .unwrap();

    broker
        .run_auto_checkout_cleanup_recovery_worker_loop(
            7,
            Some(1),
            Some(Duration::from_secs(1)),
            |broker, generation, pass_budget| {
                let deadline = Instant::now()
                    + pass_budget.unwrap_or(AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET);
                broker.auto_checkout_cleanup_recovery_pass(generation, deadline)
            },
        )
        .unwrap();

    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some("8"),
        "a stale pass cannot replace the newer request generation"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("3"),
        "a stale pass cannot complete the newer request"
    );
    assert!(
        broker
            .auto_checkout_cleanup_retry_pending(now_ms())
            .unwrap()
    );
}

#[test]
fn checkout_cleanup_timeout_keeps_request_and_cursor_durable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, "7")
        .unwrap();
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "3")
        .unwrap();
    let cursor = r#"{"version":1,"after_session_id":4,"high_water_session_id":9}"#;
    broker
        .store()
        .meta_set("auto_cleanup.cursor", cursor)
        .unwrap();

    broker
        .run_auto_checkout_cleanup_recovery_worker_loop(
            7,
            Some(8),
            Some(Duration::from_millis(10)),
            |_broker, _generation, pass_budget| {
                assert!(pass_budget.is_some());
                std::thread::sleep(Duration::from_millis(20));
                Ok(Some((
                    crate::auto_cleanup::AutoCleanupReport {
                        enabled: true,
                        deferred: 1,
                        ..crate::auto_cleanup::AutoCleanupReport::default()
                    },
                    false,
                )))
            },
        )
        .unwrap();

    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some("7")
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("3"),
        "a timed-out cleanup pass cannot complete its request"
    );
    assert_eq!(
        broker
            .store()
            .meta_get("auto_cleanup.cursor")
            .unwrap()
            .as_deref(),
        Some(cursor),
        "the worker preserves the durable fair cursor for its next attempt"
    );
    assert!(
        broker
            .auto_checkout_cleanup_retry_pending(now_ms())
            .unwrap()
    );
}

#[cfg(unix)]
#[test]
fn whole_checkout_worker_uses_its_request_and_leaves_gc_journal_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let origin = tmp.path().join("origin.git");
    let origin_text = origin.to_string_lossy().into_owned();
    let publisher = tmp.path().join("publisher");
    let repo = tmp.path().join("repo");
    git(
        tmp.path(),
        &["init", "-q", "--bare", "-b", "main", "origin.git"],
    );
    git(
        tmp.path(),
        &["clone", "-q", origin_text.as_str(), "publisher"],
    );
    std::fs::write(publisher.join(".gitignore"), "/.aethyme/\ntarget/\n.env\n").unwrap();
    std::fs::write(publisher.join("README.md"), "fixture\n").unwrap();
    git(&publisher, &["add", "-A"]);
    git(&publisher, &["commit", "-qm", "fixture"]);
    git(&publisher, &["push", "-q", "origin", "main"]);
    git(tmp.path(), &["clone", "-q", origin_text.as_str(), "repo"]);
    std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
    std::fs::write(
        repo.join(".aethyme/broker.toml"),
        "[retention]\nartifact_sweep_budget_ms = 0\nclosed_worktree_grace_hours = 0\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&repo).unwrap();
    let session = broker
        .start_worktree("merged worker candidate", None)
        .unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    std::fs::write(worktree.join("feature.txt"), "landed\n").unwrap();
    git(&worktree, &["add", "feature.txt"]);
    git(&worktree, &["commit", "-qm", "feature"]);
    let remote_branch = format!("HEAD:refs/heads/{}", session.branch);
    git(&worktree, &["push", "-q", "origin", remote_branch.as_str()]);
    git(&publisher, &["fetch", "-q", "origin"]);
    let remote_branch = format!("origin/{}", session.branch);
    git(
        &publisher,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge",
            remote_branch.as_str(),
        ],
    );
    git(&publisher, &["push", "-q", "origin", "main"]);
    git(&repo, &["fetch", "-q", "origin"]);
    broker.close(session.id).unwrap();

    let journal_path = repo.join(".aethyme/gc-journal.json");
    let journal = GcJournal::from(broker.gc_plan().unwrap());
    write_journal(&journal_path, &journal).unwrap();
    let journal_before = std::fs::read(&journal_path).unwrap();
    let deferred = crate::auto_cleanup::AutoCleanupReport {
        enabled: true,
        deferred: 1,
        ..crate::auto_cleanup::AutoCleanupReport::default()
    };
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "0")
        .unwrap();
    broker
        .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Drain, &deferred)
        .unwrap();
    let first_generation = broker
        .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
        .unwrap()
        .unwrap()
        .parse::<i64>()
        .unwrap();

    let cleanup_config = repo.join(".aethyme/config.toml");
    std::fs::write(&cleanup_config, "[cleanup]\nauto_remove = \"invalid\"\n").unwrap();
    let (invalid_report, invalid_completed) = broker
        .auto_checkout_cleanup_recovery_pass(first_generation, Instant::now())
        .unwrap()
        .expect("the invalid-policy pass acquires the cleanup lock");
    assert!(invalid_report.config_error.is_some());
    assert!(!invalid_completed);
    assert!(worktree.is_dir());
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("0"),
        "an invalid cleanup policy leaves its request pending"
    );

    std::fs::write(&cleanup_config, "[cleanup]\nauto_remove = false\n").unwrap();
    let (disabled_report, disabled_completed) = broker
        .auto_checkout_cleanup_recovery_pass(
            first_generation,
            Instant::now() + Duration::from_secs(60),
        )
        .unwrap()
        .expect("the disabled-policy pass acquires the cleanup lock");
    assert!(!disabled_report.enabled);
    assert_eq!(disabled_report.deferred, 0);
    assert!(disabled_completed);
    assert!(worktree.is_dir(), "disabled policy keeps the checkout");
    broker
        .persist_auto_checkout_cleanup_request(
            ArtifactSweepScope::Drain,
            &crate::auto_cleanup::AutoCleanupReport {
                enabled: false,
                deferred: 1,
                ..crate::auto_cleanup::AutoCleanupReport::default()
            },
        )
        .unwrap();
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some(first_generation.to_string().as_str()),
        "disabled cleanup cannot enqueue another generation"
    );

    std::fs::write(&cleanup_config, "[cleanup]\nauto_remove = true\n").unwrap();
    broker
        .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Inline, &deferred)
        .unwrap();
    let generation = broker
        .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
        .unwrap()
        .unwrap()
        .parse::<i64>()
        .unwrap();
    assert!(generation > first_generation);
    broker
        .run_auto_checkout_cleanup_recovery_worker_loop(
            generation,
            Some(ARTIFACT_SWEEP_WORKER_MAX_PASSES),
            Some(Duration::from_secs(60)),
            |broker, generation, pass_budget| {
                let deadline = Instant::now()
                    + pass_budget.unwrap_or(AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET);
                broker.auto_checkout_cleanup_recovery_pass(generation, deadline)
            },
        )
        .unwrap();

    assert!(
        !worktree.exists(),
        "the worker removes the eligible checkout through the existing proof path"
    );
    assert_eq!(
        broker.store().session(session.id).unwrap().cleanup_state,
        crate::SessionCleanupState::Cleaned
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some(generation.to_string().as_str()),
        "the exact cleanup request is completed after removal"
    );
    assert_eq!(
        std::fs::read(&journal_path).unwrap(),
        journal_before,
        "whole-checkout cleanup does not resume or rewrite an operator GC journal"
    );
}
