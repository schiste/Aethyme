//! Laps of the cache lane: when they end, rest and restart.

use super::*;

fn lap_loop_fixture() -> (tempfile::TempDir, crate::test_storage::TestStorage) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    (tmp, crate::test_storage::TestStorage::new())
}

fn count_artifact_loop_passes(exhausted: bool) -> (usize, bool) {
    let (tmp, storage) = lap_loop_fixture();
    let mut broker = storage.open(tmp.path()).unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
        .unwrap();
    let policy = load_retention_policy(tmp.path()).unwrap();
    let mut passes = 0usize;
    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            7,
            Some(ARTIFACT_SWEEP_WORKER_MAX_PASSES),
            None,
            |_broker, _policy, _remaining| {
                passes += 1;
                Ok((
                    ArtifactSweepOutcome {
                        lap_exhausted: exhausted,
                        ..ArtifactSweepOutcome::no_work(false, None)
                    },
                    0,
                ))
            },
        )
        .unwrap();
    let deferred = test_worker_retry_pending(&mut broker, now_ms()).unwrap();
    (passes, deferred)
}

#[test]
fn exhausted_lap_without_progress_stops_the_worker_after_one_pass() {
    let (passes, deferred) = count_artifact_loop_passes(true);
    assert_eq!(
        passes, 1,
        "an exhausted lap that unlinked nothing is not repeated"
    );
    assert!(deferred, "the request waits for its retry time");
    // Control: the same outcome from a pass stopped by its budget keeps
    // the three-pass no-progress allowance.
    let (passes, deferred) = count_artifact_loop_passes(false);
    assert_eq!(passes, ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES);
    assert!(deferred);
}

#[test]
fn an_empty_lap_is_whole_only_when_the_cursor_is_back_where_it_began() {
    let lap = (50, false);
    assert_eq!(empty_lap_step(lap, 50, 90), ((50, false), false));
    assert_eq!(empty_lap_step(lap, 90, 20), ((50, true), false));
    let lap = (50, true);
    assert_eq!(empty_lap_step(lap, 20, 49), ((50, true), false));
    assert_eq!(empty_lap_step(lap, 20, 50), ((50, true), true));
    assert_eq!(empty_lap_step(lap, 20, 10), ((50, true), true));
    // A pass that visited nothing (the GC lock was held) moves nothing on.
    assert_eq!(empty_lap_step(lap, 60, 60), ((50, true), false));
}

/// Run one worker loop whose passes move the cursor along `cursors` and
/// reclaim `reclaimed` entries each; returns how many passes ran.
fn run_lap_passes(broker: &mut Broker, cursors: &[i64], reclaimed: usize) -> usize {
    let policy = load_retention_policy(broker.main_root()).unwrap();
    let mut passes = 0usize;
    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            7,
            Some(cursors.len()),
            None,
            |broker, _policy, _remaining| {
                broker.artifact_sweep_meta_set(
                    ARTIFACT_SWEEP_CURSOR_KEY,
                    &cursors[passes].to_string(),
                )?;
                passes += 1;
                Ok((ArtifactSweepOutcome::no_work(false, None), reclaimed))
            },
        )
        .unwrap();
    passes
}

#[test]
fn a_whole_empty_lap_rests_the_cache_lane_until_space_is_needed() {
    let (tmp, storage) = lap_loop_fixture();
    let mut broker = storage.open(tmp.path()).unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "50")
        .unwrap();
    // The lap spans two worker runs.
    assert_eq!(run_lap_passes(&mut broker, &[90, 20], 0), 2);
    assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
    assert_eq!(run_lap_passes(&mut broker, &[60, 70], 0), 1);
    assert!(broker.artifact_sweep_worker_resting(now_ms()).unwrap());

    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RETRY_AFTER_KEY, "")
        .unwrap();
    assert!(broker.artifact_sweep_worker_resting(now_ms()).unwrap());
    assert!(
        test_worker_retry_pending(&mut broker, now_ms()).unwrap(),
        "free space is not sampled again on the next open"
    );
    let later = now_ms() + ARTIFACT_SWEEP_EMPTY_LAP_REST_MS + 1;
    assert!(!broker.artifact_sweep_worker_resting(later).unwrap());

    // A request (a session that could not be swept, a command refused for
    // lack of space) ends the rest, and forgets a lap in progress.
    broker.persist_artifact_sweep_recovery_request().unwrap();
    assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
    assert_eq!(run_lap_passes(&mut broker, &[90, 20], 0), 2);
    broker.persist_artifact_sweep_recovery_request().unwrap();
    assert_eq!(run_lap_passes(&mut broker, &[75], 0), 1);
    assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
}

#[test]
fn a_lap_follows_the_cursor_moves_of_broker_opens() {
    let (tmp, storage) = lap_loop_fixture();
    let mut broker = storage.open(tmp.path()).unwrap();
    let cursor = |broker: &mut Broker, value: &str| {
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, value)
            .unwrap();
    };
    cursor(&mut broker, "50");
    assert_eq!(run_lap_passes(&mut broker, &[90], 0), 1);
    // An open's inline pass wrapped the cursor between two worker runs.
    cursor(&mut broker, "10");
    assert_eq!(run_lap_passes(&mut broker, &[40], 0), 1);
    assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
    assert_eq!(run_lap_passes(&mut broker, &[55], 0), 1);
    assert!(broker.artifact_sweep_worker_resting(now_ms()).unwrap());
}

#[test]
fn a_request_during_the_pass_keeps_the_lane_from_resting() {
    for (requested, rests) in [(false, true), (true, false)] {
        let (tmp, storage) = lap_loop_fixture();
        let mut broker = storage.open(tmp.path()).unwrap();
        let policy = load_retention_policy(tmp.path()).unwrap();
        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                7,
                Some(1),
                None,
                |broker, _policy, _remaining| {
                    if requested {
                        broker.persist_artifact_sweep_recovery_request()?;
                    }
                    Ok((
                        ArtifactSweepOutcome {
                            lap_exhausted: true,
                            ..ArtifactSweepOutcome::no_work(false, None)
                        },
                        0,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            broker.artifact_sweep_worker_resting(now_ms()).unwrap(),
            rests,
            "requested during the pass: {requested}"
        );
    }
}

#[test]
fn only_an_exhausted_lap_with_nothing_put_off_rests() {
    for (reason, rests) in [
        ("live_session", true),
        ("worktree_lifecycle_contended", false),
        ("removal_budget_expired_before_admission", false),
        ("closed_checkout_session_changed", false),
    ] {
        let (tmp, storage) = lap_loop_fixture();
        let mut broker = storage.open(tmp.path()).unwrap();
        let policy = load_retention_policy(tmp.path()).unwrap();
        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                7,
                Some(1),
                None,
                |_broker, _policy, _remaining| {
                    let mut outcome = ArtifactSweepOutcome {
                        lap_exhausted: true,
                        ..ArtifactSweepOutcome::no_work(false, None)
                    };
                    outcome.blockers.by_reason.insert(reason.into(), 1);
                    Ok((outcome, 0))
                },
            )
            .unwrap();
        assert_eq!(
            broker.artifact_sweep_worker_resting(now_ms()).unwrap(),
            rests,
            "{reason}"
        );
    }
}

#[test]
fn low_disk_space_ends_the_rest_after_an_empty_lap() {
    let (tmp, storage) = lap_loop_fixture();
    let mut broker = storage.open(tmp.path()).unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "50")
        .unwrap();
    assert_eq!(run_lap_passes(&mut broker, &[20, 60], 0), 2);
    assert!(broker.artifact_sweep_worker_resting(now_ms()).unwrap());
    // No volume has this much room, so every sample is below it.
    std::fs::write(
        tmp.path().join(".aethyme/broker.toml"),
        format!(
            "[retention]\nartifact_sweep_headroom_bytes = {}\n",
            i64::MAX
        ),
    )
    .unwrap();
    assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
}

#[test]
fn a_lap_that_reclaims_anything_does_not_rest() {
    let (tmp, storage) = lap_loop_fixture();
    let mut broker = storage.open(tmp.path()).unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "50")
        .unwrap();
    assert_eq!(run_lap_passes(&mut broker, &[90, 20], 0), 2);
    assert_eq!(run_lap_passes(&mut broker, &[60], 1), 1);
    assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
    // The count starts again from here, so passing 50 is no whole lap.
    assert_eq!(run_lap_passes(&mut broker, &[90, 55], 0), 2);
    assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
}

#[test]
fn exhausted_lap_with_progress_keeps_going() {
    let (tmp, storage) = lap_loop_fixture();
    let mut broker = storage.open(tmp.path()).unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
        .unwrap();
    let policy = load_retention_policy(tmp.path()).unwrap();
    let mut passes = 0usize;
    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            7,
            Some(ARTIFACT_SWEEP_WORKER_MAX_PASSES),
            None,
            |_broker, _policy, _remaining| {
                passes += 1;
                let reclaimed = usize::from(passes == 1);
                Ok((
                    ArtifactSweepOutcome {
                        lap_exhausted: true,
                        ..ArtifactSweepOutcome::no_work(false, None)
                    },
                    reclaimed,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        passes, 2,
        "unlinking entries earns one more pass, then the lap stops"
    );
}

#[test]
fn sweep_pass_that_examines_every_session_but_stays_incomplete_reports_it() {
    let (tmp, storage) = lap_loop_fixture();
    let root = tmp.path().to_path_buf();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\n",
    )
    .unwrap();
    let mut broker = storage.open(&root).unwrap();
    let live = broker.start_worktree("live alias owner", None).unwrap();
    let worktree = PathBuf::from(&live.worktree_path);
    let now = now_ms();
    let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    // A closed row that names the live session's checkout: it is
    // sheltered, so the lap cannot finish, but every session is examined.
    connection
        .execute(
            "INSERT INTO sessions (worktree_path, branch, origin, status,
                 cleanup_state, closed_at, created_at, updated_at, last_activity_at)
             VALUES (?1, 'agent/leftover', 'adopted', 'cleaned', 'closed', ?2, ?2, ?2, ?2)",
            rusqlite::params![worktree.to_string_lossy(), now - 10 * 86_400_000],
        )
        .unwrap();
    drop(connection);
    let policy = load_retention_policy(&root).unwrap();
    let (outcome, _) = broker
        .sweep_artifacts_autonomously_with_progress(
            &policy,
            ArtifactSweepScope::AutomaticContinuation,
        )
        .unwrap();
    assert!(!outcome.complete, "{outcome:?}");
    assert!(outcome.lap_exhausted, "{outcome:?}");
}

#[test]
fn worker_laps_again_for_a_request_that_arrived_during_its_lap() {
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
    let complete = || {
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
    };

    let mut passes = 0;
    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            7,
            None,
            None,
            |broker, _policy, _remaining| {
                passes += 1;
                if passes == 1 {
                    // A finish that found the lock held, mid-lap.
                    broker.persist_artifact_sweep_recovery_request()?;
                }
                complete()
            },
        )
        .unwrap();
    assert_eq!(passes, 2, "the new request buys one more lap");
    let requested = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
        .unwrap()
        .unwrap();
    assert!(requested.parse::<i64>().unwrap() > 7);
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap(),
        Some(requested.clone()),
        "the second lap completes the newer request"
    );

    // A pass limit still bounds the worker: the newer request stays
    // pending for the next open rather than being acknowledged.
    let mut passes = 0;
    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            requested.parse().unwrap(),
            Some(1),
            None,
            |broker, _policy, _remaining| {
                passes += 1;
                broker.persist_artifact_sweep_recovery_request()?;
                complete()
            },
        )
        .unwrap();
    assert_eq!(passes, 1);
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap(),
        Some(requested),
        "only the generation the lap covered is acknowledged"
    );
    assert!(broker.artifact_sweep_recovery_requested().unwrap());
}
