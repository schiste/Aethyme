//! Deleting trash entries, and what stops it.

use super::*;

/// An entry a process still uses is passed over, not waited on: the
/// entries behind it are deleted in the same run, and it is deleted by a
/// later run once nothing uses it (its row stays recorded meanwhile).
#[test]
fn an_entry_in_use_never_blocks_the_entries_behind_it() {
    let (owner, _storage, mut broker) = fixture();
    let mut moved = Vec::new();
    for label in ["first in use", "second free"] {
        let (session, worktree) = closed(&mut broker, label, |_| {});
        let current = broker.store_ref().session(session.id).unwrap();
        let _lane = RetirementLaneScope::enter();
        broker
            .remove_checkout_through_trash(&current, &worktree, true)
            .unwrap();
        moved.push(session.id);
    }
    let entries = broker
        .checkout_trash_rows()
        .into_iter()
        .flat_map(|(dir, entries)| {
            entries
                .into_iter()
                .filter(|(_, row)| !row.stripped)
                .map(move |(name, row)| (dir.join(name), row.session_id))
        })
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 2, "{entries:?}");
    // Rows are ordered by name, which is the drain's order: the first
    // is the one the drain reaches first.
    let (first, _) = entries[0].clone();
    let (second, _) = entries[1].clone();
    let inside = std::fs::canonicalize(&first).unwrap();
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
            pid: std::process::id(),
            command: "shell".into(),
            descriptor: "cwd".into(),
            file_type: Some("DIR".into()),
            path: inside.clone(),
        }]),
    ));
    let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
    let far = Instant::now() + Duration::from_secs(600);

    let passed_over = broker.drain_checkout_trash_with_lock(Some(&lock), far);
    assert_eq!(
        (passed_over.entries_in_use, passed_over.entries_pending),
        (1, 1),
        "{passed_over:?}"
    );
    assert!(passed_over.failed.is_empty(), "{passed_over:?}");
    assert!(inside.exists(), "the entry in use is kept");
    assert!(!second.exists(), "the entry behind it went in the same run");
    let held_name = first.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(passed_over.in_use_names, vec![held_name.clone()]);
    // Recorded as passed over, it no longer counts toward "behind",
    // however old it is.
    broker
        .store_ref()
        .meta_set(
            CHECKOUT_RETIREMENT_PROGRESS_KEY,
            &serde_json::to_string(&CheckoutRetirementProgress {
                trash_in_use_entries: passed_over.in_use_names.clone(),
                ..CheckoutRetirementProgress::default()
            })
            .unwrap(),
        )
        .unwrap();
    let rows = broker.checkout_trash_rows();
    assert_eq!(broker.checkout_trash_deletable_backlog(&rows).entries, 0);
    assert_eq!(
        crate::checkout_trash::TrashBacklog::of(&rows).entries,
        1,
        "{held_name} still counts for the advice"
    );

    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));
    let retried = broker.drain_checkout_trash_with_lock(Some(&lock), far);
    assert_eq!(retried.entries_pending, 0, "{retried:?}");
    assert!(!inside.exists(), "retried once nothing uses it");
    assert_eq!(moved.len(), 2);
}

/// The drain has its own share of the run: a third, half while the
/// trash is behind. Phases that ran to the lane's deadline still leave
/// it that whole share, and phases that end early leave it the rest.
#[test]
fn the_drain_keeps_its_own_budget() {
    let window = Duration::from_secs(180);
    let started = Instant::now();
    let deadline = started + window;
    assert_eq!(
        retirement_sweep_deadline(started, window, false),
        started + window * 2 / 3
    );
    assert_eq!(
        retirement_sweep_deadline(started, window, true),
        started + window / 2,
        "behind, the phases before the drain get half"
    );
    assert_eq!(
        trash_drain_deadline(deadline, started + Duration::from_secs(30), window, true),
        deadline,
        "phases that ended early leave the drain the rest of the lane"
    );
    assert_eq!(
        trash_drain_deadline(deadline, deadline, window, false),
        deadline + window / 3,
        "phases that overran still leave the drain its share"
    );
    assert_eq!(
        trash_drain_deadline(deadline, deadline, window, true),
        deadline + window / 2
    );
    assert_eq!(next_trash_growing_runs(2, 10, 11), 3);
    assert_eq!(next_trash_growing_runs(2, 10, 10), 2);
    assert_eq!(next_trash_growing_runs(2, 10, 9), 0);
}

/// `broker status` names a trash backlog a day old, or one that grew
/// for several runs in a row, and stays quiet otherwise.
#[test]
fn status_names_a_trash_backlog_that_is_old_or_growing() {
    let (_owner, _storage, mut broker) = fixture();
    let mut has_advice = |progress: &CheckoutRetirementProgress| {
        broker
            .store_ref()
            .meta_set(
                CHECKOUT_RETIREMENT_PROGRESS_KEY,
                &serde_json::to_string(progress).unwrap(),
            )
            .unwrap();
        broker
            .status(crate::clock::epoch_ms())
            .unwrap()
            .advice
            .iter()
            .any(|advice| advice.id == "cleanup.trash-backlog")
    };
    let now = crate::clock::epoch_ms();
    let recent = CheckoutRetirementProgress {
        trash_pending: 40,
        trash_oldest_entry_ms: Some(now - 60_000),
        trash_growing_runs: 1,
        ..CheckoutRetirementProgress::default()
    };
    assert!(!has_advice(&recent));
    assert!(has_advice(&CheckoutRetirementProgress {
        trash_oldest_entry_ms: Some(now - crate::checkout_trash::TRASH_BACKLOG_AGE_MS - 1),
        ..recent.clone()
    }));
    assert!(has_advice(&CheckoutRetirementProgress {
        trash_growing_runs: TRASH_GROWING_RUNS_ADVICE_AT,
        ..recent.clone()
    }));
    assert!(!has_advice(&CheckoutRetirementProgress {
        trash_pending: 0,
        trash_growing_runs: TRASH_GROWING_RUNS_ADVICE_AT,
        ..recent
    }));
}

/// The deleter leaves an entry alone while a process still has its
/// working directory inside, and deletes it once the process is gone.
#[test]
fn the_deleter_never_deletes_an_entry_a_process_still_uses() {
    let (owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "still inside", |_| {});
    let current = broker.store_ref().session(session.id).unwrap();
    {
        let _lane = RetirementLaneScope::enter();
        broker
            .remove_checkout_through_trash(&current, &worktree, true)
            .unwrap();
    }
    let (trash_dir, entry) = broker
        .checkout_trash_rows()
        .into_iter()
        .flat_map(|(dir, entries)| entries.into_keys().map(move |name| (dir.clone(), name)))
        .next()
        .unwrap();
    let inside = std::fs::canonicalize(trash_dir.join(&entry)).unwrap();
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
            pid: std::process::id(),
            command: "shell".into(),
            descriptor: "cwd".into(),
            file_type: Some("DIR".into()),
            path: inside.clone(),
        }]),
    ));
    let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
    let far = Instant::now() + Duration::from_secs(600);

    let held = broker.drain_checkout_trash_with_lock(Some(&lock), far);
    assert_eq!(
        (
            held.entries_removed,
            held.entries_in_use,
            held.entries_pending
        ),
        (0, 1, 1),
        "{held:?}"
    );
    assert!(inside.exists());

    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Incomplete {
            reason: "lsof timed out".into(),
            observed: Vec::new(),
        },
    ));
    let unknown = broker.drain_checkout_trash_with_lock(Some(&lock), far);
    assert!(unknown.process_use_unknown, "{unknown:?}");
    assert_eq!(unknown.entries_removed, 0);
    assert!(inside.exists());

    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));
    let drained = broker.drain_checkout_trash_with_lock(Some(&lock), far);
    assert_eq!(drained.entries_removed, 1, "{drained:?}");
    assert!(!inside.exists());
}

/// An open-file observation the run cannot take completely is not a
/// verdict about any checkout: the lap stops where it needed it, keeps
/// nothing in memory, says so, and the next run retires it.
#[test]
fn an_unavailable_process_observation_stops_the_lap_and_retries() {
    let (_owner, _storage, mut broker) = fixture();
    let (first, first_path) = closed(&mut broker, "first", |_| {});
    let (second, second_path) = closed(&mut broker, "second", |_| {});
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Incomplete {
            reason: "lsof exceeded its time limit".into(),
            observed: Vec::new(),
        },
    ));

    let stalled = run(&mut broker);

    assert!(stalled.process_use_unavailable, "{stalled:#?}");
    assert_eq!(
        stalled.examined, 1,
        "the lap stopped at the first: {stalled:#?}"
    );
    assert_eq!(stalled.kept.get("process_use_unknown"), Some(&1));
    assert!(!stalled.lap_complete);
    assert!(first_path.exists() && second_path.exists());
    assert!(broker.checkout_retirement_keeps().is_empty());
    assert!(
        broker
            .checkout_retirement_progress()
            .process_use_unavailable
    );

    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));
    let resumed = run(&mut broker);
    assert_eq!(resumed.retired_clean, 2, "{resumed:#?}");
    assert!(is_cleaned(&broker, first.id) && is_cleaned(&broker, second.id));
    assert!(
        !broker
            .checkout_retirement_progress()
            .process_use_unavailable
    );
}

/// A session whose checkout is in the trash but whose cleaned record was
/// lost is recorded as cleaned, not skipped forever.
#[test]
fn a_trashed_session_missing_its_cleaned_record_is_reconciled() {
    let (owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "lost record", |_| {});
    std::fs::rename(&worktree, owner.path().join("gone")).unwrap();
    broker
        .record_checkout_trash_row(
            &owner.path().join("pool/.aethyme-checkout-trash"),
            "0000000000001-1-1-1",
            crate::checkout_trash::TrashRow {
                device: 1,
                inode: 1,
                session_id: session.id,
                failures: 0,
                pending: false,
                creator_pid: 0,
                creator_started_ms: 0,
                stripped: false,
                scratch: false,
                verification: false,
                identity_mismatch: None,
                environments_pending: false,
            },
        )
        .unwrap();
    let report = run(&mut broker);
    assert_eq!(report.reconciled_trashed, 1, "{report:#?}");
    assert!(is_cleaned(&broker, session.id));
}

/// The deleter never runs without the host-wide lock: held elsewhere,
/// or unavailable, it deletes nothing (no weaker fallback lock).
#[test]
fn the_deleter_never_runs_without_the_host_lock() {
    let (owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "locked out", |_| {});
    let current = broker.store_ref().session(session.id).unwrap();
    let _lane = RetirementLaneScope::enter();
    broker
        .remove_checkout_through_trash(&current, &worktree, true)
        .unwrap();
    let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
    let held = crate::checkout_trash::try_deleter_lock(&lock)
        .unwrap()
        .unwrap();
    let far = Instant::now() + Duration::from_secs(600);

    let busy = broker.drain_checkout_trash_with_lock(Some(&lock), far);
    let unavailable = broker.drain_checkout_trash_with_lock(None, far);
    drop(held);
    let drained = broker.drain_checkout_trash_with_lock(Some(&lock), far);

    assert_eq!((busy.entries_removed, busy.entries_pending), (0, 1));
    assert_eq!(
        (unavailable.entries_removed, unavailable.entries_pending),
        (0, 1)
    );
    assert_eq!(drained.entries_removed, 1, "{drained:?}");
}

/// With another GC holding the lock, the sweep reports the lane as
/// yielded; a read-only snapshot confirms nothing.
#[test]
fn a_held_lock_is_reported_and_a_snapshot_writes_nothing() {
    let (_owner, _storage, mut broker) = fixture();
    let (_, old, _) = stale_unconfirmable_trash_entry(&mut broker, "snapshot");
    assert!(!broker.store_ref().is_read_only());
    let root = broker.main_root().to_path_buf();
    if let Ok(mut snapshot) = crate::Broker::open_snapshot(&root) {
        assert!(snapshot.store_ref().is_read_only());
        if let Ok(report) = snapshot.gc_sweep_artifacts() {
            assert_eq!(report.checkout_trash.confirmed_this_pass, 0);
        }
    }
    assert!(row_of(&broker, &old).is_some_and(|row| row.pending));

    let _lock = crate::gc::GcLock::acquire(&root).unwrap();
    let report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(report.artifact_lane, crate::ArtifactSweepLane::GcLockHeld);
}

/// A session whose cleaned record was lost after its checkout was
/// trashed and drained is reconciled from the tombstone.
#[test]
fn a_lost_cleaned_record_is_reconciled_after_the_drain() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "tombstone", |_| {});
    let first = run(&mut broker);
    assert_eq!(first.retired_clean, 1, "{first:#?}");
    assert!(retired_away(&worktree));
    assert!(broker.checkout_trash_rows().is_empty(), "drained");
    // The cleaned record is lost, as a database error would leave it.
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET cleanup_state = 'closed', cleanup_completed_at = NULL WHERE id = ?1",
            [session.id],
        )
        .unwrap();
    broker.mark_session_in_set(CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY, session.id, true);

    let second = run(&mut broker);
    assert_eq!(second.reconciled_trashed, 1, "{second:#?}");
    assert!(is_cleaned(&broker, session.id));
}
