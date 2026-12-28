//! What the apply step checks again after selection.

use super::*;

/// Apply re-reads the open sessions under its locks: an open session
/// that starts on a selected checkout after selection keeps it.
#[cfg(unix)]
#[test]
fn apply_refuses_a_checkout_an_open_session_started_on_after_selection() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, worktree) = closed_landed_checkout(&mut broker, "opened after selection");
    let key = std::fs::canonicalize(&worktree)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let plan = broker.auto_cleanup_plan_now(None).unwrap().unwrap();
    assert_eq!(plan.selected_worktrees(), vec![key.clone()]);
    let at = now_ms();
    rusqlite::Connection::open(broker.store().db_path())
        .unwrap()
        .execute(
            "INSERT INTO sessions (worktree_path, branch, origin, status,
                 cleanup_state, created_at, updated_at, last_activity_at)
                 VALUES (?1, 'agent/late-open', 'spawned', 'active', 'open', ?2, ?2, ?2)",
            rusqlite::params![worktree.to_string_lossy(), at],
        )
        .unwrap();
    let report = broker.auto_cleanup_apply_now(plan).unwrap().unwrap();
    assert!(report.removed.is_empty(), "{report:#?}");
    assert!(worktree.exists());
    // The fresh read refuses it: kept (the open session overlaps it) or
    // deferred (its path cannot be resolved against the open one yet),
    // never removed.
    let kept = report.kept.iter().find(|kept| kept.worktree == key);
    assert!(
        kept.is_some_and(|kept| kept.reason.starts_with("changed before removal: ")
            || kept.reason.starts_with("removal failed: "))
            || (kept.is_none() && report.deferred == 1),
        "{report:#?}"
    );
}

/// The host deleter slot is taken only right before Git removes a
/// checkout. A removal that finds it kept by another repository's worker
/// waits the bounded wait and is put off (the checkout stays, the slice
/// ends `host_deleter_busy` with a minute's retry) instead of the run
/// queueing for minutes; with the slot free the next slice removes the
/// checkout and gives the slot back.
#[cfg(unix)]
#[test]
fn a_removal_waits_only_briefly_for_the_host_deleter_slot() {
    use crate::gc::unattended_pacing::{
        self, FakeClock, PressureSample, Scripted, UnattendedPacer, UnlinkRate,
    };
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let (_session, worktree) = closed_landed_checkout(&mut broker, "removed once it is free");
    let host = tempfile::tempdir().unwrap();
    let take = |host: &std::path::Path| match crate::gc::wait_for_host_deleter_slot(
        Some(host),
        Duration::ZERO,
        Duration::from_millis(1),
        |_| unreachable!(),
    )
    .0
    {
        crate::gc::HostDeleterSlot::Held(lock) => Some(lock),
        _ => None,
    };
    let other = take(host.path()).expect("another worker deletes");
    let clock = FakeClock::new();
    let _scope = unattended_pacing::install(
        UnattendedPacer::new(
            UnlinkRate::Unlimited,
            Box::new(clock.clone()),
            Box::new(Scripted {
                samples: vec![PressureSample::default()],
                reads: Default::default(),
            }),
        )
        .with_host_directory(Some(host.path().to_path_buf())),
    );

    broker.run_capacity_removal_slice(Instant::now()).unwrap();
    let busy = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(busy.trigger, "steady", "{busy:#?}");
    assert_eq!(
        busy.stop_reason.as_deref(),
        Some("host_deleter_busy"),
        "{busy:#?}"
    );
    assert_eq!(busy.outcome, "lock_busy", "{busy:#?}");
    assert_eq!(busy.removed, 0, "{busy:#?}");
    assert_eq!(busy.host_slot_wait_ms, 2_000, "{busy:#?}");
    assert_eq!(busy.host_slot_held_ms, 0, "{busy:#?}");
    assert_eq!(busy.retry_in_ms, Some(60_000), "{busy:#?}");
    assert!(worktree.exists());
    assert!(!unattended_pacing::host_deleter_slot_held());

    drop(other);
    broker.end_steady_removal_back_off_for_test();
    broker.end_steady_removal_hard_retry_for_test();
    broker.run_capacity_removal_slice(Instant::now()).unwrap();
    let removed = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(removed.removed, 1, "{removed:#?}");
    assert!(!worktree.exists());
    assert_eq!(removed.host_slot_wait_ms, 0, "{removed:#?}");
    assert!(
        !unattended_pacing::host_deleter_slot_held(),
        "given back after the removal's charge"
    );
    assert!(take(host.path()).is_some(), "free for the other worker");
}

/// A group whose removal a busy host deleter slot put off is judged
/// again by the next slice: the lap cursor is never left past it, and
/// the next slice removes it.
#[cfg(unix)]
#[test]
fn a_lap_group_put_off_by_a_busy_slot_is_judged_first_again() {
    use crate::gc::unattended_pacing::{
        self, FakeClock, PressureSample, Scripted, UnattendedPacer, UnlinkRate,
    };
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let (session, worktree) = closed_landed_checkout(&mut broker, "lap group put off");
    while !broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .is_some_and(|state| state.complete)
    {}
    let host = tempfile::tempdir().unwrap();
    let other = match crate::gc::wait_for_host_deleter_slot(
        Some(host.path()),
        Duration::ZERO,
        Duration::from_millis(1),
        |_| unreachable!(),
    )
    .0
    {
        crate::gc::HostDeleterSlot::Held(lock) => lock,
        _ => panic!("another worker deletes"),
    };
    let _scope = unattended_pacing::install(
        UnattendedPacer::new(
            UnlinkRate::Unlimited,
            Box::new(FakeClock::new()),
            Box::new(Scripted {
                samples: vec![PressureSample::default()],
                reads: Default::default(),
            }),
        )
        .with_host_directory(Some(host.path().to_path_buf())),
    );
    broker.run_capacity_removal_slice(Instant::now()).unwrap();
    let busy = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        busy.stop_reason.as_deref(),
        Some("host_deleter_busy"),
        "{busy:#?}"
    );
    assert_eq!(busy.host_slot_busy, 1, "{busy:#?}");
    let position = broker.capacity_removal_lap_position().unwrap();
    assert!(
        position.after_session_id < session.id && position.lap_remaining >= 1,
        "the cursor went back before it: {position:?}"
    );
    assert!(worktree.exists());

    drop(other);
    broker.end_steady_removal_back_off_for_test();
    broker.end_steady_removal_hard_retry_for_test();
    broker.run_capacity_removal_slice(Instant::now()).unwrap();
    let removed = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(removed.removed, 1, "{removed:#?}");
    assert!(!worktree.exists());
}

/// A put-off group the lap had already passed has its priority memo
/// entry dropped and the lap cursor moved back before it, so the lap
/// reaches it again first.
#[cfg(unix)]
#[test]
fn a_put_off_group_moves_the_lap_cursor_back_before_it() {
    let (_owner, _storage, mut broker, sessions) = closed_priority_fixture(3);
    broker
        .auto_cleanup_plan_with_group_inspector_limited(
            None,
            1,
            RemovalSelection::Probe,
            false,
            |_, group, _, _, _| {
                Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                    worktree: group.worktree.to_string_lossy().into_owned(),
                    sessions: group.sessions.iter().map(|session| session.id).collect(),
                    reason: "injected inspection".into(),
                    ..Default::default()
                }))
            },
        )
        .unwrap();
    let passed = broker.capacity_removal_lap_position().unwrap();
    assert_eq!(passed.after_session_id, sessions[2].id, "{passed:?}");
    let middle = std::fs::canonicalize(&sessions[1].worktree_path)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut memo = PriorityMemo::decode(None);
    memo.remember(middle.clone(), true, PriorityOutcome::Selected, now_ms());
    broker
        .store()
        .meta_set(PRIORITY_MEMO_KEY, &serde_json::to_string(&memo).unwrap())
        .unwrap();

    broker
        .judge_put_off_groups_first(&[(middle.clone(), sessions[1].id)])
        .unwrap();
    let rewound = broker.capacity_removal_lap_position().unwrap();
    assert_eq!(rewound.after_session_id, sessions[1].id - 1, "{rewound:?}");
    assert!(rewound.lap_remaining >= 2, "{rewound:?}");
    let memo = PriorityMemo::decode(
        broker
            .store()
            .meta_get(PRIORITY_MEMO_KEY)
            .unwrap()
            .as_deref(),
    );
    assert!(!memo.entries.contains_key(&middle), "{memo:?}");
    // A group the lap has not reached yet leaves the cursor alone.
    broker
        .judge_put_off_groups_first(&[(String::new(), sessions[2].id)])
        .unwrap();
    assert_eq!(broker.capacity_removal_lap_position().unwrap(), rewound);
}

/// Moving the lap cursor back for a put-off group is only an ordering
/// hint: when another pass moved the cursor meanwhile, the conflict is
/// counted and not an error, the other pass's cursor stays, and the
/// priority memo entry is still dropped.
#[cfg(unix)]
#[test]
fn a_cursor_conflict_while_moving_back_is_not_an_error() {
    let (_owner, _storage, mut broker, sessions) = closed_priority_fixture(2);
    broker
        .auto_cleanup_plan_with_group_inspector_limited(
            None,
            1,
            RemovalSelection::Probe,
            false,
            |_, group, _, _, _| {
                Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                    worktree: group.worktree.to_string_lossy().into_owned(),
                    sessions: group.sessions.iter().map(|session| session.id).collect(),
                    reason: "injected inspection".into(),
                    ..Default::default()
                }))
            },
        )
        .unwrap();
    let passed = broker.capacity_removal_lap_position().unwrap();
    let first = std::fs::canonicalize(&sessions[0].worktree_path)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut memo = PriorityMemo::decode(None);
    memo.remember(first.clone(), true, PriorityOutcome::Selected, now_ms());
    broker
        .store()
        .meta_set(PRIORITY_MEMO_KEY, &serde_json::to_string(&memo).unwrap())
        .unwrap();
    PUT_OFF_CURSOR_RACE.with(|flag| flag.set(true));
    let result = broker.judge_put_off_groups_first(&[(first.clone(), sessions[0].id)]);
    PUT_OFF_CURSOR_RACE.with(|flag| flag.set(false));
    result.expect("a cursor conflict is not an error");
    let after = broker.capacity_removal_lap_position().unwrap();
    assert_eq!(
        after.after_session_id, passed.after_session_id,
        "not moved back over the other pass's cursor: {after:?}"
    );
    assert_eq!(
        after.high_water_session_id,
        passed.high_water_session_id + 1,
        "the other pass's write stays: {after:?}"
    );
    let memo = PriorityMemo::decode(
        broker
            .store()
            .meta_get(PRIORITY_MEMO_KEY)
            .unwrap()
            .as_deref(),
    );
    assert!(!memo.entries.contains_key(&first), "{memo:?}");
}

/// Selection that reuses the pass's open-session index and runs one deep
/// verdict still hands apply a checkout apply re-proves under its locks:
/// a file written after selection keeps it.
#[cfg(unix)]
#[test]
fn apply_still_refuses_a_checkout_changed_after_selection() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, worktree) = closed_landed_checkout(&mut broker, "changed after selection");
    let key = std::fs::canonicalize(&worktree)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let plan = broker.auto_cleanup_plan_now(None).unwrap().unwrap();
    assert_eq!(plan.selected_worktrees(), vec![key.clone()]);
    std::fs::write(worktree.join("late.txt"), "late work\n").unwrap();
    let report = broker.auto_cleanup_apply_now(plan).unwrap().unwrap();
    assert!(report.removed.is_empty(), "{report:#?}");
    assert!(worktree.join("late.txt").is_file());
    let kept = kept_for(&report, &key);
    assert!(
        kept.reason.starts_with("changed before removal: "),
        "{kept:?}"
    );
    assert_eq!(kept.code, "uncommitted_changes", "{kept:?}");
}

#[cfg(unix)]
#[test]
fn auto_cleanup_preserves_candidate_after_git_removal_timeout() {
    let owner = tempfile::tempdir().unwrap();
    let repository = owner.path().join("repository");
    std::fs::create_dir_all(&repository).unwrap();
    git(&repository, &["init", "-q", "-b", "main"]);
    git(&repository, &["config", "user.name", "Auto cleanup test"]);
    git(
        &repository,
        &["config", "user.email", "auto-cleanup@example.invalid"],
    );
    git(&repository, &["commit", "--allow-empty", "-qm", "initial"]);

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&repository).unwrap();
    let session = broker
        .start_worktree("auto cleanup candidate", None)
        .unwrap();
    let worktree = Path::new(&session.worktree_path).to_path_buf();
    broker.close(session.id).unwrap();
    let evidence = worktree.join("keep-for-retry.txt");
    std::fs::write(&evidence, b"preserve this candidate").unwrap();
    let spawned_owner = broker.store().session(session.id).unwrap();
    let spawned_instance_witness = broker
        .store()
        .spawned_worktree_instance_witness(session.id)
        .unwrap()
        .expect("the production spawn path records its instance witness");
    let candidate = AutoCleanupCandidate {
        worktree: worktree.clone(),
        spawned_owner: spawned_owner.clone(),
        spawned_instance_witness: Some(spawned_instance_witness),
        sessions: vec![spawned_owner],
    };
    let proof = ContainmentProof {
        head: "fixture-head".into(),
        containing_commit: "fixture-containing-commit".into(),
        proof: "ancestry".into(),
        interrupted_removal_deletions: 0,
        ownership_reproof: None,
    };

    let result = crate::git::with_git_deadline(Duration::ZERO, || {
        broker.remove_auto_cleanup_candidate(&candidate, &proof)
    });
    assert!(result.is_err(), "expired Git budget must refuse removal");
    assert_eq!(
        std::fs::read(&evidence).unwrap(),
        b"preserve this candidate"
    );
    assert_eq!(
        broker.store().session(session.id).unwrap().cleanup_state,
        SessionCleanupState::Closed,
        "failed removal must leave the candidate available for retry"
    );
}

#[test]
fn auto_cleanup_preserves_a_path_git_left_after_removal() {
    let owner = tempfile::tempdir().unwrap();
    let replacement = owner.path().join("replacement-worktree");
    std::fs::create_dir(&replacement).unwrap();
    let evidence = replacement.join("keep.txt");
    std::fs::write(&evidence, b"preserve replacement").unwrap();

    let result = ensure_auto_cleanup_path_absent(&replacement);

    assert!(result.is_err(), "a remaining path is not proof of removal");
    assert_eq!(std::fs::read(evidence).unwrap(), b"preserve replacement");
}
