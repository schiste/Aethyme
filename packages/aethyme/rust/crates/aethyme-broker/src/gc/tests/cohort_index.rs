//! The index of sessions sharing a checkout, and its full lap.

use super::*;

/// Two closed checkouts, a complete cohort index, and compaction on with
/// nothing due, so a pass does only its index work.
fn compaction_index_fixture() -> (
    tempfile::TempDir,
    crate::test_storage::TestStorage,
    Broker,
    i64,
) {
    let (temporary, storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (first, _, _) = closed_artifact_cache(&mut broker, "cohort index first");
    closed_artifact_cache(&mut broker, "cohort index second");
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\ncompact_closed_worktrees = true\nclosed_worktree_grace_hours = 360\nauto_cleanup_worktrees_on_finish = false\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    (temporary, storage, broker, first)
}

fn cohort_index_state(broker: &mut Broker) -> crate::store::cleanup_cohort::CleanupCohortScanState {
    broker
        .store()
        .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)
        .unwrap()
        .unwrap()
}

fn run_compaction_index_pass(broker: &mut Broker) {
    broker
        .auto_compact_checkout_recovery_pass(Instant::now() + AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
        .unwrap();
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            .unwrap()
            .as_deref(),
        Some("compact_checkout_seeded=0 no_due_candidates"),
        "the pass got past its index gate"
    );
}

#[test]
fn a_second_compaction_pass_reuses_the_complete_cohort_index_without_writing() {
    let (_temporary, _storage, mut broker, _first) = compaction_index_fixture();
    run_compaction_index_pass(&mut broker);
    let before = cohort_index_state(&mut broker);
    assert!(before.complete);
    crate::store::cleanup_cohort::install_cohort_write_log_for_test(broker.store().connection());

    run_compaction_index_pass(&mut broker);

    // Rewinding a complete lap on every pass bumped the alias generation
    // and rewrote every session row, ancestor and group each time.
    let after = cohort_index_state(&mut broker);
    assert_eq!(after, before, "no lap is rewound and no page committed");
    assert_eq!(
        crate::store::cleanup_cohort::cohort_writes_for_test(broker.store().connection()),
        Vec::new()
    );
}

#[test]
fn a_dirty_session_rewrites_only_its_own_cohort_row() {
    let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
    run_compaction_index_pass(&mut broker);
    let before = cohort_index_state(&mut broker);
    // The stored row no longer matches what the path resolves to, and
    // the session is dirty: the drain rewrites that row and no other.
    assert_eq!(
        broker
            .store()
            .connection()
            .execute(
                "UPDATE cleanup_cohort_scan_rows SET git_dir = '/stale/git-dir'
                     WHERE session_id = ?1",
                [first],
            )
            .unwrap(),
        1
    );
    assert_eq!(
        broker
            .store()
            .mark_cleanup_cohort_rows_dirty(
                crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                &[first],
            )
            .unwrap(),
        1
    );
    crate::store::cleanup_cohort::install_cohort_write_log_for_test(broker.store().connection());

    run_compaction_index_pass(&mut broker);

    let after = cohort_index_state(&mut broker);
    assert!(after.complete && after.pending_dirty_rows == 0);
    assert_eq!(
        after.alias_refresh_generation, before.alias_refresh_generation,
        "a dirty row is drained in place, not by a new lap"
    );
    let writes = crate::store::cleanup_cohort::cohort_writes_for_test(broker.store().connection());
    assert!(
        writes
            .iter()
            .any(|(table, _, session)| table == "rows" && *session == first),
        "{writes:?}"
    );
    assert!(
        writes.iter().all(|(_, _, session)| *session == first),
        "only the dirty session's rows are written: {writes:?}"
    );
}

#[test]
fn the_full_cohort_lap_is_still_rewound_once_its_interval_elapsed() {
    let (_temporary, _storage, mut broker, _first) = compaction_index_fixture();
    run_compaction_index_pass(&mut broker);
    let before = cohort_index_state(&mut broker);
    // The lap was first seen at the epoch: far more than the interval ago.
    broker
        .artifact_sweep_meta_set(
            CLEANUP_COHORT_LAP_VERIFIED_KEY,
            &format!("{}:0", before.alias_refresh_generation),
        )
        .unwrap();
    crate::store::cleanup_cohort::install_cohort_write_log_for_test(broker.store().connection());

    run_compaction_index_pass(&mut broker);

    let after = cohort_index_state(&mut broker);
    assert!(after.complete);
    assert_eq!(
        after.alias_refresh_generation,
        before.alias_refresh_generation + 1,
        "an elapsed interval re-verifies every registered path"
    );
    assert!(after.progress_sequence > before.progress_sequence);
    // The re-verification resolved every row and found nothing changed.
    assert_eq!(
        crate::store::cleanup_cohort::cohort_writes_for_test(broker.store().connection()),
        Vec::new()
    );
    let recorded = broker
        .artifact_sweep_meta_get(CLEANUP_COHORT_LAP_VERIFIED_KEY)
        .unwrap()
        .unwrap();
    assert!(
        recorded.starts_with(&format!("{}:", after.alias_refresh_generation)),
        "{recorded}"
    );
    assert_ne!(recorded, format!("{}:0", after.alias_refresh_generation));
}

fn cohort_resolution_error(broker: &mut Broker, session_id: i64) -> Option<Option<String>> {
    broker
        .store()
        .connection()
        .query_row(
            "SELECT resolution_error FROM cleanup_cohort_scan_rows WHERE session_id = ?1",
            [session_id],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
}

/// The index never authorizes a removal on its own. A complete index the
/// compaction lane reuses still records another closed session at a
/// directory of its own; on disk that session's registered path is now a
/// symlink to the candidate's checkout. Removing the candidate would
/// delete what the other session's path names, so the alias re-audit
/// under the lifecycle claim must refuse and keep the checkout.
#[test]
fn a_reused_index_with_a_retargeted_alias_refuses_the_removal() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (target, target_path, _) = closed_artifact_cache(&mut broker, "alias target");
    std::fs::write(target_path.join("unique-commit.txt"), "alias target work").unwrap();
    git(&target_path, &["add", "unique-commit.txt"]);
    git(
        &target_path,
        &["commit", "-qm", "preserved alias target work"],
    );
    std::fs::write(target_path.join("recover-me.txt"), "alias target work").unwrap();

    let parent = root.parent().unwrap().to_path_buf();
    let elsewhere = parent.join("alias-elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let alias = parent.join("alias-registered-path");
    std::os::unix::fs::symlink(&elsewhere, &alias).unwrap();
    broker
        .store()
        .connection()
        .execute(
            "INSERT INTO sessions (
                     worktree_path, branch, origin, status, cleanup_state, closed_at,
                     created_at, updated_at, last_activity_at
                 ) VALUES (?1, 'agent/alias-registered', 'adopted', 'cleaned', 'closed', 1, 1, 1, 1)",
            [alias.to_string_lossy()],
        )
        .unwrap();
    let indexed = broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .unwrap();
    assert!(
        indexed.complete && indexed.unresolved_rows == 0,
        "{indexed:?}"
    );

    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = true\nstrict = false\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\ncompact_closed_worktrees = true\nclosed_worktree_grace_hours = 360\nauto_cleanup_worktrees_on_finish = false\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    broker
        .store()
        .request_closed_spawned_checkout_compactions(&[target], 360, now_ms())
        .unwrap();
    assert_eq!(
        broker
            .store()
            .due_checkout_cleanup_compactions(now_ms(), 8)
            .unwrap(),
        vec![target]
    );
    // The lane saw this lap just now, so it reuses it as it is.
    broker
        .cleanup_cohort_lap_verified_at(indexed.alias_refresh_generation, now_ms())
        .unwrap();

    // SQLite does not see this: the stored index still says elsewhere.
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&target_path, &alias).unwrap();

    broker
        .auto_compact_checkout_recovery_pass(Instant::now() + AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
        .unwrap();

    let status = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
        .unwrap();
    assert!(
        target_path.join("recover-me.txt").exists(),
        "the checkout an alias names is kept: {status:?}"
    );
    let after = cohort_index_state(&mut broker);
    assert_eq!(
        after.alias_refresh_generation, indexed.alias_refresh_generation,
        "the stale index was reused, not refreshed first"
    );
    assert!(
        after.pending_dirty_rows >= 1,
        "the alias re-audit found the retargeted path and marked it dirty: {after:?} {status:?}"
    );
    assert!(
        broker
            .store()
            .next_pending_checkout_compaction_at()
            .unwrap()
            .is_some(),
        "the compaction request is kept for a fresh pass"
    );
}

#[test]
fn an_unresolved_row_is_retried_once_per_interval_without_a_full_lap() {
    let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
    run_compaction_index_pass(&mut broker);
    let initial = cohort_index_state(&mut broker);

    // A stored lookup failure is re-resolved by itself on the next pass.
    set_cohort_resolution_error(&mut broker, first, Some("transient lookup failure"));
    run_compaction_index_pass(&mut broker);
    assert_eq!(cohort_resolution_error(&mut broker, first), Some(None));
    let retried = cohort_index_state(&mut broker);
    assert!(retried.complete && retried.unresolved_rows == 0);
    assert_eq!(
        retried.alias_refresh_generation, initial.alias_refresh_generation,
        "only the unresolved row is walked"
    );

    // The same row failing again within the interval is not retried:
    // no dirty marker, no revision bump, no index write, no lap.
    set_cohort_resolution_error(&mut broker, first, Some("still failing"));
    let revisions = broker.store().cleanup_authority_revisions().unwrap();
    crate::store::cleanup_cohort::install_cohort_write_log_for_test(broker.store().connection());
    broker
        .auto_compact_checkout_recovery_pass(Instant::now() + AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
        .unwrap();
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            .unwrap()
            .as_deref(),
        Some("compact_checkout_alias_index_incomplete")
    );
    assert_eq!(
        cohort_resolution_error(&mut broker, first),
        Some(Some("still failing".to_owned()))
    );
    assert_eq!(
        broker.store().cleanup_authority_revisions().unwrap(),
        revisions,
        "a skipped retry leaves concurrent alias checks valid"
    );
    assert_eq!(
        crate::store::cleanup_cohort::cohort_writes_for_test(broker.store().connection()),
        Vec::new()
    );
    assert_eq!(
        cohort_index_state(&mut broker).alias_refresh_generation,
        initial.alias_refresh_generation
    );

    // Once the interval has passed it is retried again.
    broker
        .artifact_sweep_meta_set(
            CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY,
            &format!("{{\"{first}\":0}}"),
        )
        .unwrap();
    run_compaction_index_pass(&mut broker);
    assert_eq!(cohort_resolution_error(&mut broker, first), Some(None));
    assert_eq!(
        cohort_index_state(&mut broker).alias_refresh_generation,
        initial.alias_refresh_generation
    );
}

#[test]
fn an_unresolved_row_whose_session_is_gone_is_removed_without_a_full_lap() {
    let (_temporary, _storage, mut broker, _first) = compaction_index_fixture();
    run_compaction_index_pass(&mut broker);
    let initial = cohort_index_state(&mut broker);
    let orphan = 999_999i64;
    broker
        .store()
        .connection()
        .execute(
            "INSERT INTO cleanup_cohort_scan_rows (
                     namespace, session_id, raw_path, canonical_path, git_dir,
                     resolution_error, cleanup_state
                 ) VALUES (?1, ?2, '/tmp/aethyme-orphaned-row', '/tmp/aethyme-orphaned-row',
                           NULL, 'session row was deleted', 'closed')",
            rusqlite::params![
                crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                orphan
            ],
        )
        .unwrap();
    assert_eq!(cohort_index_state(&mut broker).unresolved_rows, 1);

    run_compaction_index_pass(&mut broker);

    assert_eq!(
        cohort_resolution_error(&mut broker, orphan),
        None,
        "the orphaned row is removed, as the delete trigger would have done"
    );
    let after = cohort_index_state(&mut broker);
    assert!(after.complete && after.unresolved_rows == 0 && after.pending_dirty_rows == 0);
    assert_eq!(
        after.alias_refresh_generation, initial.alias_refresh_generation,
        "no full lap is rewound for it"
    );
}

#[test]
fn a_critical_memory_stop_leaves_the_cohort_cursor_consistent() {
    use crate::gc::unattended_pacing::{
        self, FakeClock, PressureSample, Scripted, UnattendedPacer, UnlinkRate,
    };
    let (_temporary, _storage, mut broker, _first) = compaction_index_fixture();
    let before = cohort_index_state(&mut broker);
    let scope = unattended_pacing::install(UnattendedPacer::new(
        UnlinkRate::Unlimited,
        Box::new(FakeClock::new()),
        Box::new(Scripted {
            samples: vec![PressureSample {
                memory_elevated: Some(true),
                ..PressureSample::default()
            }],
            reads: Default::default(),
        }),
    ));

    let stopped = broker
        .refresh_cleanup_cohort_aliases_paced(Some(Instant::now() + Duration::from_secs(5)), true)
        .unwrap();
    drop(scope);

    assert!(stopped.pressure_stopped);
    let state = stopped.state.unwrap();
    assert!(!state.complete);
    assert_eq!(
        state.alias_refresh_generation,
        before.alias_refresh_generation + 1
    );
    assert_eq!(state.after_session_id, 0, "no page was taken");
    assert!(state.after_session_id <= state.high_water_session_id);
    assert_eq!(state, cohort_index_state(&mut broker), "what is stored");
    assert!(
        broker.store().connection().is_autocommit(),
        "no transaction is left open"
    );

    // The stopped lap resumes; it is not rewound again.
    let resumed = broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .unwrap();
    assert!(resumed.complete);
    assert_eq!(
        resumed.alias_refresh_generation,
        state.alias_refresh_generation
    );
}

/// Make the stored row of `session_id` differ from what its path
/// resolves to and mark it dirty, so a drain must rewrite it.
fn stale_dirty_cohort_row(broker: &mut Broker, session_id: i64) {
    broker
        .store()
        .connection()
        .execute(
            "UPDATE cleanup_cohort_scan_rows SET git_dir = '/stale/git-dir'
                 WHERE session_id = ?1",
            [session_id],
        )
        .unwrap();
    assert_eq!(
        broker
            .store()
            .mark_cleanup_cohort_rows_dirty(
                crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                &[session_id],
            )
            .unwrap(),
        1
    );
}

fn indexed_session_ids(broker: &mut Broker) -> Vec<i64> {
    broker
        .store()
        .connection()
        .prepare("SELECT session_id FROM cleanup_cohort_scan_rows ORDER BY session_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<i64>, _>>()
        .unwrap()
}

/// The catch-up chose to drain a dirty row from state it read; a
/// foreground walker drains it and completes the lap before the
/// catch-up walks. The catch-up must keep that lap, not rewind a new
/// one (which would make the foreground removal's alias re-audit refuse
/// and leave the index incomplete for a whole lap).
#[test]
fn a_lap_completed_after_the_catch_up_read_its_state_is_not_rewound() {
    let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
    run_compaction_index_pass(&mut broker);
    let before = cohort_index_state(&mut broker);
    stale_dirty_cohort_row(&mut broker, first);
    AFTER_COHORT_INDEX_READ_FOR_TEST.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(|broker: &mut Broker| {
            let foreground = broker
                .refresh_cleanup_cohort_aliases(None)
                .unwrap()
                .unwrap();
            assert!(foreground.complete && foreground.pending_dirty_rows == 0);
        }));
    });

    broker
        .compact_checkout_index_catch_up(COMPACT_INDEX_CATCH_UP_BUDGET)
        .unwrap();

    assert!(AFTER_COHORT_INDEX_READ_FOR_TEST.with(|hook| hook.borrow().is_none()));
    let after = cohort_index_state(&mut broker);
    assert!(after.complete, "{after:?}");
    assert_eq!(
        after.alias_refresh_generation, before.alias_refresh_generation,
        "the completed lap is kept"
    );
}

/// The catch-up has its own budget: a compaction pass budget below the
/// old 75 s carve-out still drains the index and runs the pass.
#[test]
fn a_short_pass_budget_still_lets_the_index_catch_up() {
    let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
    run_compaction_index_pass(&mut broker);
    stale_dirty_cohort_row(&mut broker, first);

    broker
        .auto_compact_checkout_recovery_pass(Instant::now() + Duration::from_secs(65))
        .unwrap();

    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            .unwrap()
            .as_deref(),
        Some("compact_checkout_seeded=0 no_due_candidates")
    );
    let after = cohort_index_state(&mut broker);
    assert!(after.complete && after.pending_dirty_rows == 0, "{after:?}");
}

/// With no walk time the unresolved retry is not taken: no dirty mark,
/// no revision bump, and the row's retry slot is still free next time.
#[test]
fn no_retry_slot_is_used_when_the_catch_up_has_no_time() {
    let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
    run_compaction_index_pass(&mut broker);
    set_cohort_resolution_error(&mut broker, first, Some("lookup failed"));
    let revisions = broker.store().cleanup_authority_revisions().unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());

    broker
        .compact_checkout_index_catch_up(Duration::ZERO)
        .unwrap();

    drop(installed);
    assert_eq!(
        recorder
            .totals()
            .1
            .get("auto_compact_cohort_index_catch_up_skipped_no_time"),
        Some(&1)
    );
    assert_eq!(
        broker.store().cleanup_authority_revisions().unwrap(),
        revisions
    );
    assert_eq!(
        broker
            .artifact_sweep_meta_get(CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY)
            .unwrap(),
        None,
        "no retry slot was taken"
    );

    broker
        .compact_checkout_index_catch_up(COMPACT_INDEX_CATCH_UP_BUDGET)
        .unwrap();
    assert_eq!(cohort_resolution_error(&mut broker, first), Some(None));
}

/// A retry time or lap marker in the future (the clock stepped back)
/// counts as expired rather than holding work off until the clock
/// catches up.
#[test]
fn times_in_the_future_count_as_expired() {
    let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
    run_compaction_index_pass(&mut broker);
    let future = now_ms() + 60 * 60 * 1_000;

    set_cohort_resolution_error(&mut broker, first, Some("lookup failed"));
    broker
        .artifact_sweep_meta_set(
            CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY,
            &format!("{{\"{first}\":{future}}}"),
        )
        .unwrap();
    run_compaction_index_pass(&mut broker);
    assert_eq!(
        cohort_resolution_error(&mut broker, first),
        Some(None),
        "a future retry time does not hold the retry off"
    );

    let before = cohort_index_state(&mut broker);
    broker
        .artifact_sweep_meta_set(
            CLEANUP_COHORT_LAP_VERIFIED_KEY,
            &format!("{}:{future}", before.alias_refresh_generation),
        )
        .unwrap();
    run_compaction_index_pass(&mut broker);
    assert_eq!(
        cohort_index_state(&mut broker).alias_refresh_generation,
        before.alias_refresh_generation + 1,
        "a future lap marker does not hold re-verification off"
    );
    assert!(interval_elapsed(future, now_ms(), 1_000));
    assert!(!interval_elapsed(now_ms(), now_ms(), 60_000));
}

/// Unresolved rows are read from a rotating cursor, so rows before it
/// are reached by wrapping around rather than never.
#[test]
fn unresolved_rows_before_the_cursor_are_reached_by_wrapping() {
    let (_temporary, _storage, mut broker, _first) = compaction_index_fixture();
    run_compaction_index_pass(&mut broker);
    let ids = indexed_session_ids(&mut broker);
    assert!(ids.len() >= 2, "{ids:?}");
    for id in &ids {
        set_cohort_resolution_error(&mut broker, *id, Some("lookup failed"));
    }
    broker
        .artifact_sweep_meta_set(
            CLEANUP_COHORT_UNRESOLVED_CURSOR_KEY,
            &ids.last().unwrap().to_string(),
        )
        .unwrap();

    run_compaction_index_pass(&mut broker);

    for id in &ids {
        assert_eq!(
            cohort_resolution_error(&mut broker, *id),
            Some(None),
            "{id}"
        );
    }
}
