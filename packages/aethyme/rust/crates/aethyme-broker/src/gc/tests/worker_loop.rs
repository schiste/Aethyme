//! What ends a worker run and what it leaves for the next.

use super::*;

#[test]
fn incomplete_worker_keeps_request_and_a_new_pressure_request_retries_it() {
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
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
        .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
        .unwrap();
    let policy = load_retention_policy(root).unwrap();

    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            7,
            None,
            None,
            |_broker, _policy, _remaining| {
                Ok((
                    ArtifactSweepOutcome {
                        directories_reclaimed: 0,
                        complete: false,
                        auto_cleanup: None,
                        lap_exhausted: false,
                        ..ArtifactSweepOutcome::no_work(false, None)
                    },
                    0,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some("7"),
        "a stalled cache removal leaves its durable request pending"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("3")
    );
    assert!(test_worker_retry_pending(&mut broker, now_ms()).unwrap());

    broker.persist_artifact_sweep_recovery_request().unwrap();
    let retry_generation = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
        .unwrap()
        .unwrap();
    assert!(retry_generation.parse::<i64>().unwrap() > 7);
    assert!(!test_worker_retry_pending(&mut broker, now_ms()).unwrap());
    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            retry_generation.parse().unwrap(),
            None,
            None,
            |_broker, _policy, _remaining| {
                Ok((
                    ArtifactSweepOutcome {
                        directories_reclaimed: 1,
                        entries_reclaimed: 1,
                        complete: true,
                        auto_cleanup: None,
                        lap_exhausted: false,
                        ..ArtifactSweepOutcome::no_work(true, None)
                    },
                    1,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some(retry_generation.as_str()),
        "a subsequent eligible pass records the requested generation"
    );
    assert!(!test_worker_retry_pending(&mut broker, now_ms()).unwrap());
}

#[test]
fn cache_lane_error_still_dispatches_due_checkout_cleanup() {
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
    let mut cleanup_dispatched = false;

    broker
        .run_cleanup_after_cache_lane(
            Err(BrokerOpError::RetentionConfig(
                crate::RetentionConfigError::Parse("invalid fixture retention policy".into()),
            )),
            |broker| {
                cleanup_dispatched = true;
                assert!(broker.auto_checkout_cleanup_recovery_requested()?);
                Ok(())
            },
        )
        .unwrap();

    assert!(cleanup_dispatched);
    assert!(test_worker_retry_pending(&mut broker, now_ms()).unwrap());
    assert!(broker.auto_checkout_cleanup_recovery_requested().unwrap());
    assert!(
        !broker
            .auto_checkout_cleanup_retry_pending(now_ms())
            .unwrap()
    );

    let mut cleanup_dispatched_after_db_error = false;
    let result = broker.run_cleanup_after_cache_lane(
        Err(BrokerOpError::Store(crate::BrokerError::Sqlite(
            rusqlite::Error::InvalidQuery,
        ))),
        |_broker| {
            cleanup_dispatched_after_db_error = true;
            Ok(())
        },
    );
    assert!(result.is_err(), "database errors remain fatal");
    assert!(!cleanup_dispatched_after_db_error);
}

#[test]
fn positive_partial_worker_progress_is_capped_and_later_retry_completes() {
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
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
        .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
        .unwrap();
    let policy = load_retention_policy(root).unwrap();
    let mut passes = 0;

    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            7,
            Some(2),
            None,
            |_broker, _policy, _remaining| {
                passes += 1;
                Ok((
                    ArtifactSweepOutcome {
                        directories_reclaimed: 1,
                        entries_reclaimed: 1,
                        complete: false,
                        auto_cleanup: None,
                        lap_exhausted: false,
                        ..ArtifactSweepOutcome::no_work(false, None)
                    },
                    1,
                ))
            },
        )
        .unwrap();
    assert_eq!(passes, 2, "positive progress cannot bypass the pass cap");
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("3"),
        "partial work must not advance the completed request generation"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some("7"),
        "the request remains durable across the bounded worker exit"
    );
    assert!(test_worker_retry_pending(&mut broker, now_ms()).unwrap());
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            .unwrap()
            .as_deref(),
        Some("pass_limit passes=2 entries=2")
    );

    broker.persist_artifact_sweep_recovery_request().unwrap();
    let retry_generation = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
        .unwrap()
        .unwrap();
    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            retry_generation.parse().unwrap(),
            Some(1),
            None,
            |_broker, _policy, _remaining| {
                Ok((
                    ArtifactSweepOutcome {
                        directories_reclaimed: 1,
                        entries_reclaimed: 1,
                        complete: true,
                        auto_cleanup: None,
                        lap_exhausted: false,
                        ..ArtifactSweepOutcome::no_work(true, None)
                    },
                    1,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some(retry_generation.as_str()),
        "a later eligible pass completes the retained request"
    );
}

#[test]
fn worker_wall_clock_limit_keeps_request_pending_after_positive_progress() {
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
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
        .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
        .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "4")
        .unwrap();
    let policy = load_retention_policy(root).unwrap();
    let mut passes = 0;

    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            7,
            None,
            Some(Duration::from_millis(1)),
            |_broker, _policy, _remaining| {
                passes += 1;
                std::thread::sleep(Duration::from_millis(2));
                Ok((
                    ArtifactSweepOutcome {
                        directories_reclaimed: 0,
                        complete: false,
                        auto_cleanup: None,
                        lap_exhausted: false,
                        ..ArtifactSweepOutcome::no_work(false, None)
                    },
                    1,
                ))
            },
        )
        .unwrap();

    assert_eq!(
        passes, 1,
        "positive progress cannot exceed the time ceiling"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some("7")
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("3"),
        "partial work never advances the completed request generation"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
            .unwrap()
            .as_deref(),
        Some("4"),
        "the timeout preserves the cursor for a later worker"
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            .unwrap()
            .as_deref(),
        Some("time_limit passes=1 entries=1")
    );
    assert!(test_worker_retry_pending(&mut broker, now_ms()).unwrap());
}
