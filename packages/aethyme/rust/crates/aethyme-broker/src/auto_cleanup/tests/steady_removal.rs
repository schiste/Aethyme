//! Worker slices without capacity pressure.

use super::*;

/// Without capacity pressure the worker still removes a closed checkout
/// whose pull request merged: removal follows merges, not pressure. The
/// slice runs with the steady limits, the priority lane names the
/// checkout, and the next steady slice waits a minute.
#[test]
fn without_pressure_the_worker_removes_a_merged_checkout() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (session, landed) = closed_landed_checkout(&mut broker, "steady merged");
    record_merged_pull_request(&mut broker, session.id, 301);
    assert!(
        !broker.checkout_capacity_pressure(Some(Instant::now() + Duration::from_secs(30))),
        "one checkout of the default limit is no pressure"
    );
    assert_eq!(
        broker.checkout_removal_trigger_due(now_ms()).unwrap(),
        Some(crate::gc::CheckoutRemovalTrigger::Steady),
        "landed removal is due without pressure"
    );

    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a steady slice runs without pressure");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!landed.exists());
    assert!(
        report.lanes.is_some_and(|lanes| !lanes.capacity_pressure),
        "{report:#?}"
    );
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "steady", "{slice:#?}");
    assert_eq!(slice.outcome, "removed", "{slice:#?}");
    assert_eq!(slice.removal_cap, 4, "the steady allowance: {slice:#?}");
    assert!(slice.budget_ms <= 60_000, "{slice:#?}");
    assert!(slice.priority_examined >= 1, "{slice:#?}");
    assert_eq!(slice.priority_removed, 1, "{slice:#?}");
    assert_eq!(slice.lap_removed, 0, "{slice:#?}");
    assert_eq!(slice.idle_streak, 0, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(60_000), "{slice:#?}");
    assert!(
        !broker.capacity_removal_due(now_ms()).unwrap(),
        "the next steady slice waits its minute"
    );
}

/// Without pressure a closed checkout whose work never landed is judged
/// and kept: the steady trigger changes when removal runs, never what
/// is removable.
#[test]
fn without_pressure_a_checkout_whose_work_did_not_land_is_kept() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    git(&root, &["remote", "set-head", "origin", "main"]);
    let (session, worktree) = landed_lane_session(&mut broker, "steady unlanded", None);
    broker
        .close_abandoning_unpushed(session.id, "closed unlanded checkout fixture")
        .unwrap();
    // Even a recorded merge does not stand in for the landing proof.
    record_merged_pull_request(&mut broker, session.id, 302);

    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a steady slice runs without pressure");
    assert!(report.removed.is_empty(), "{report:#?}");
    assert!(worktree.join(format!("work-{}.txt", session.id)).is_file());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "steady", "{slice:#?}");
    assert_eq!(slice.removed, 0, "{slice:#?}");
    assert!(slice.examined >= 1, "the checkout was judged: {slice:#?}");
    assert!(
        slice
            .kept_by_code
            .get("not_contained")
            .is_some_and(|kept| *kept >= 1),
        "kept because its commit is not on the default branch: {slice:#?}"
    );
}

/// A steady slice that finds nothing removable backs off, and each such
/// slice in a row waits longer (5, then 10 minutes), so an idle
/// repository costs a worker run at most every half hour. A removal
/// resets the wait to a minute.
#[test]
fn steady_removal_backs_off_while_nothing_is_removable() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_kept_session, kept) = closed_landed_checkout(&mut broker, "steady keeps notes");
    std::fs::write(kept.join("notes.txt"), "somebody's notes\n").unwrap();

    let first = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a steady slice runs without pressure");
    assert!(first.removed.is_empty(), "{first:#?}");
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "steady", "{slice:#?}");
    assert_eq!(slice.idle_streak, 1, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(5 * 60_000), "{slice:#?}");
    assert!(!broker.capacity_removal_due(now_ms()).unwrap());
    assert!(
        broker
            .run_capacity_removal_slice(Instant::now())
            .unwrap()
            .is_none(),
        "no slice runs before the back-off ends"
    );

    // Past the back-off: the next empty slice waits twice as long.
    broker.end_steady_removal_back_off_for_test();
    assert!(broker.capacity_removal_due(now_ms()).unwrap());
    broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("the back-off ended");
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.idle_streak, 2, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(10 * 60_000), "{slice:#?}");
    assert!(kept.join("notes.txt").is_file());

    // A landed checkout ends the idle run.
    let (session, landed) = closed_landed_checkout(&mut broker, "steady after idle");
    record_merged_pull_request(&mut broker, session.id, 303);
    broker.end_steady_removal_back_off_for_test();
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("the back-off ended");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!landed.exists());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.idle_streak, 0, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(60_000), "{slice:#?}");
}

/// `[cleanup] auto_remove = false` turns the steady removal off too.
#[test]
fn steady_removal_honors_auto_remove_off() {
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[cleanup]\nauto_remove = false\n"));
    let (session, landed) = closed_landed_checkout(&mut broker, "steady disabled");
    record_merged_pull_request(&mut broker, session.id, 304);
    assert_eq!(broker.checkout_removal_trigger_due(now_ms()).unwrap(), None);
    assert!(
        broker
            .run_capacity_removal_slice(Instant::now())
            .unwrap()
            .is_none()
    );
    assert!(landed.exists());
}

/// Git failing to remove checkouts after it started deleting stops the
/// slice at the second failure, with the ten-minute back-off, even
/// though removal allowance and passes remain.
#[test]
fn a_slice_stops_after_two_failed_removals() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..4)
        .map(|index| closed_landed_checkout(&mut broker, &format!("fails {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    GIT_REMOVAL_FAILS_PART_WAY.with(|flag| flag.set(true));
    let report = broker.run_capacity_removal_slice(Instant::now());
    GIT_REMOVAL_FAILS_PART_WAY.with(|flag| flag.set(false));
    let report = report.unwrap().expect("pressure runs a slice");
    assert!(report.removed.is_empty(), "{report:#?}");
    assert!(worktrees.iter().all(|path| path.exists()));
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "pressure", "{slice:#?}");
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("removal_failures"),
        "{slice:#?}"
    );
    assert_eq!(slice.removal_failures, 2, "{slice:#?}");
    assert_eq!(slice.passes, 2, "{slice:#?}");
    assert_eq!(
        slice.kept_by_code.get("removal_failed"),
        Some(&2),
        "{slice:#?}"
    );
    assert_eq!(slice.retry_in_ms, Some(600_000), "{slice:#?}");
}

/// Steady removal never touches an open session's checkout: it judges
/// closed checkouts only.
#[test]
fn steady_removal_leaves_an_open_sessions_checkout() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let open = broker.start_worktree("steady open", None).unwrap();
    let open_path = PathBuf::from(&open.worktree_path);
    let (session, landed) = closed_landed_checkout(&mut broker, "steady closed");
    record_merged_pull_request(&mut broker, session.id, 305);
    record_merged_pull_request(&mut broker, open.id, 306);
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a closed checkout makes steady removal due");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!landed.exists());
    assert!(open_path.is_dir(), "the open session keeps its checkout");
    assert!(
        report
            .removed
            .iter()
            .all(|removed| !removed.sessions.contains(&open.id)),
        "{report:#?}"
    );
}

/// A landed checkout still inside `closed_worktree_grace_hours` is kept
/// (`in_grace`) by the steady slice and removed by a later one once the
/// grace no longer covers it.
#[test]
fn steady_removal_waits_for_the_closed_worktree_grace() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\nclosed_worktree_grace_hours = 1\n",
    )
    .unwrap();
    let (session, landed) = closed_landed_checkout(&mut broker, "steady in grace");
    record_merged_pull_request(&mut broker, session.id, 307);
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a closed checkout makes steady removal due");
    assert!(report.removed.is_empty(), "{report:#?}");
    assert!(landed.exists());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.kept_by_code.get("in_grace"), Some(&1), "{slice:#?}");

    // The grace no longer covers it (here: the grace is set to zero).
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\nclosed_worktree_grace_hours = 0\n",
    )
    .unwrap();
    broker.end_steady_removal_back_off_for_test();
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("the back-off ended");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!landed.exists());
}

/// One steady selection judges at most 16 groups of the lap, and the
/// lap cursor stops on the last group it judged, so the next steady
/// pass resumes there.
#[test]
fn a_steady_selection_judges_at_most_sixteen_lap_groups() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    // Cleanup requests not yet due: only the lap names these groups.
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\nclosed_worktree_grace_hours = 72\n",
    )
    .unwrap();
    git(&root, &["remote", "set-head", "origin", "main"]);
    let mut ids = Vec::new();
    for index in 0..18 {
        let session = broker
            .start_worktree(&format!("steady lap {index}"), None)
            .unwrap();
        broker
            .close_abandoning_unpushed(session.id, "steady lap fixture")
            .unwrap();
        ids.push(session.id);
    }
    ids.sort_unstable();
    while !broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .is_some_and(|state| state.complete)
    {}
    let mut judged = Vec::new();
    let plan = broker
        .auto_cleanup_plan_with_group_inspector_limited(
            None,
            1,
            RemovalSelection::Steady,
            false,
            |_, group, _, _, _| {
                judged.push(group.cursor_session_id);
                Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                    worktree: group.worktree.to_string_lossy().into_owned(),
                    sessions: group.sessions.iter().map(|session| session.id).collect(),
                    reason: "injected steady inspection".into(),
                    ..Default::default()
                }))
            },
        )
        .unwrap();
    let lanes = plan.report.lanes.unwrap();
    assert_eq!(lanes.removal_priority_examined, 0, "{lanes:?}");
    assert_eq!(judged.len(), STEADY_LAP_GROUPS_PER_PASS, "{judged:?}");
    assert_eq!(lanes.removal_examined, STEADY_LAP_GROUPS_PER_PASS);
    assert_eq!(judged, ids[..16].to_vec(), "oldest first");
    let cursor = decode_auto_cleanup_cursor(
        broker
            .store()
            .meta_get(AUTO_CLEANUP_CURSOR_KEY)
            .unwrap()
            .as_deref(),
    );
    assert_eq!(
        cursor.after_session_id, ids[15],
        "the cursor stops on the last group judged"
    );
}

/// The busiest repository's stall: a steady pass that selects nothing
/// used to end the slice although most of the lap was never judged. Here
/// the first pass judges eight kept merged checkouts and sixteen kept lap
/// groups and selects nothing; the slice goes on and its next pass
/// reaches and removes the landed checkout.
#[test]
fn an_unfinished_steady_lap_reaches_a_landed_checkout_in_the_same_slice() {
    // No checkout limit: two dozen closed checkouts never make pressure.
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let mut kept = Vec::new();
    for index in 0..8 {
        let (session, worktree) =
            closed_checkout_with_notes(&mut broker, &format!("merged kept {index}"));
        record_merged_pull_request(&mut broker, session.id, 400 + index);
        kept.push(worktree);
    }
    for index in 0..STEADY_LAP_GROUPS_PER_PASS {
        kept.push(closed_checkout_with_notes(&mut broker, &format!("lap kept {index}")).1);
    }
    let (_session, landed) = closed_landed_checkout(&mut broker, "landed late in the lap");

    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a steady slice runs without pressure");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(
        !landed.exists(),
        "the landed checkout is removed in this slice"
    );
    assert!(kept.iter().all(|path| path.exists()));
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "steady", "{slice:#?}");
    assert!(
        slice.passes >= 2,
        "the slice went on past its first pass: {slice:#?}"
    );
    assert!(
        slice.priority_memo_skips >= 8,
        "the kept merged checkouts are not judged again: {slice:#?}"
    );
    assert_eq!(slice.idle_streak, 0, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(60_000), "{slice:#?}");
}

/// A steady slice that removes nothing while the lap is unfinished is
/// not idle: the next one is due a minute later and the back-off does
/// not grow. Only the slice that reaches the end of the lap with nothing
/// removed starts the back-off (5 minutes).
#[test]
fn steady_removal_backs_off_only_after_a_full_empty_lap() {
    // No checkout limit: thirty closed checkouts never make pressure.
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let kept = (0..30)
        .map(|index| closed_checkout_with_notes(&mut broker, &format!("kept {index}")).1)
        .collect::<Vec<_>>();
    // Room for one pass only: the lock gap after it (at least half a
    // second) leaves less than the five-second minimum slice.
    let one_pass = crate::gc::CapacitySliceLimits {
        budget: Duration::from_millis(5_400),
        ..crate::gc::CapacitySliceLimits::WORKER
    };
    broker
        .run_capacity_removal_slice_with(Instant::now(), one_pass)
        .unwrap();
    let first = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(first.trigger, "steady", "{first:#?}");
    assert!(
        !first.lap_completed,
        "thirty groups need more than one pass: {first:#?}"
    );
    assert_eq!(first.outcome, "lap_unfinished", "{first:#?}");
    assert_eq!(
        first.idle_streak, 0,
        "no back-off before a full lap: {first:#?}"
    );
    assert_eq!(first.retry_in_ms, Some(60_000), "{first:#?}");

    let mut completed = None;
    for _ in 0..4 {
        broker.end_steady_removal_back_off_for_test();
        broker
            .run_capacity_removal_slice(Instant::now())
            .unwrap()
            .expect("a steady slice runs");
        let slice = broker.last_capacity_removal_slice().unwrap();
        assert_eq!(slice.removed, 0, "{slice:#?}");
        if slice.lap_completed {
            completed = Some(slice);
            break;
        }
        assert_eq!(slice.idle_streak, 0, "{slice:#?}");
        assert_eq!(slice.retry_in_ms, Some(60_000), "{slice:#?}");
    }
    let completed = completed.expect("the lap ends within a few slices");
    assert_eq!(
        completed.stop_reason.as_deref(),
        Some("lap_complete"),
        "{completed:#?}"
    );
    assert_eq!(completed.outcome, "nothing_removable", "{completed:#?}");
    assert_eq!(completed.idle_streak, 1, "{completed:#?}");
    assert_eq!(completed.retry_in_ms, Some(5 * 60_000), "{completed:#?}");
    assert!(!broker.capacity_removal_due(now_ms()).unwrap());
    assert!(kept.iter().all(|path| path.exists()));
}

/// After a pressure episode ends (here the limit was raised) the worker
/// switches to steady removal at once: the pressure back-off does not
/// hold it.
#[test]
fn steady_removal_follows_a_pressure_episode() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_kept_session, kept) = closed_landed_checkout(&mut broker, "pressure keeps notes");
    std::fs::write(kept.join("notes.txt"), "somebody's notes\n").unwrap();
    limit_checkouts_to_one(&broker);
    broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("pressure runs a slice");
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "pressure", "{slice:#?}");
    assert!(slice.retry_in_ms.is_some(), "{slice:#?}");

    std::fs::remove_file(broker.main_root().join(".aethyme/config.toml")).unwrap();
    let (session, landed) = closed_landed_checkout(&mut broker, "steady after pressure");
    record_merged_pull_request(&mut broker, session.id, 308);
    assert_eq!(
        broker.checkout_removal_trigger_due(now_ms()).unwrap(),
        Some(crate::gc::CheckoutRemovalTrigger::Steady)
    );
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("steady removal runs despite the pressure back-off");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!landed.exists());
    assert!(kept.join("notes.txt").is_file());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "steady", "{slice:#?}");
}

/// With `max_checkouts = 0` there is never pressure, even when a count
/// recorded against an earlier limit says otherwise: the slice runs as
/// steady removal.
#[test]
fn a_disabled_limit_runs_steady_removal_despite_a_stale_count() {
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let (session, landed) = closed_landed_checkout(&mut broker, "no limit");
    record_merged_pull_request(&mut broker, session.id, 309);
    broker.record_checkout_usage(5, 1);
    assert!(broker.recorded_checkout_capacity_pressure());
    assert_eq!(
        broker.checkout_removal_trigger_due(now_ms()).unwrap(),
        Some(crate::gc::CheckoutRemovalTrigger::Steady)
    );
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("steady removal runs with the limit disabled");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!landed.exists());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "steady", "{slice:#?}");
    assert_eq!(slice.removal_cap, 4, "{slice:#?}");
}

/// The failed-removal cap holds on the steady path too, and its wait is
/// not shortened by a checkout that lands meanwhile.
#[test]
fn a_steady_slice_stops_after_two_failed_removals() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..3)
        .map(|index| closed_landed_checkout(&mut broker, &format!("steady fails {index}")).1)
        .collect::<Vec<_>>();
    GIT_REMOVAL_FAILS_PART_WAY.with(|flag| flag.set(true));
    let report = broker.run_capacity_removal_slice(Instant::now());
    GIT_REMOVAL_FAILS_PART_WAY.with(|flag| flag.set(false));
    let report = report.unwrap().expect("a steady slice runs");
    assert!(report.removed.is_empty(), "{report:#?}");
    assert!(worktrees.iter().all(|path| path.exists()));
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "steady", "{slice:#?}");
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("removal_failures"),
        "{slice:#?}"
    );
    assert_eq!(slice.removal_failures, 2, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(600_000), "{slice:#?}");
    let (_session, _landed) = closed_landed_checkout(&mut broker, "lands during the wait");
    assert!(
        !broker.steady_removal_due(now_ms()).unwrap(),
        "a new landing does not cut the failure back-off short"
    );
}

/// Steady removal needs a closed checkout to be due: a repository with
/// none never wakes the worker for it.
#[test]
fn steady_removal_is_not_due_without_a_closed_checkout() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let _open = broker.start_worktree("only open work", None).unwrap();
    assert!(!broker.steady_removal_due(now_ms()).unwrap());
    assert_eq!(broker.checkout_removal_trigger_due(now_ms()).unwrap(), None);
    assert!(
        broker
            .run_capacity_removal_slice(Instant::now())
            .unwrap()
            .is_none()
    );
    assert!(broker.last_capacity_removal_slice().is_none());
}

/// A hard retry set while a worker run is going (a held lock, memory
/// pressure, failures in another lane) stops its continuation slices.
#[test]
fn a_hard_retry_set_mid_run_stops_continuation_slices() {
    // No checkout limit: thirty-four closed checkouts never make pressure.
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let kept = (0..34)
        .map(|index| closed_checkout_with_notes(&mut broker, &format!("hard kept {index}")).1)
        .collect::<Vec<_>>();
    while !broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .is_some_and(|state| state.complete)
    {}
    let one_pass = crate::gc::CapacitySliceLimits {
        budget: Duration::from_millis(5_400),
        pass_budget: Duration::from_millis(400),
        ..crate::gc::CapacitySliceLimits::WORKER
    };
    crate::gc::HARD_RETRY_BETWEEN_SLICES.with(|flag| flag.set(true));
    let run = broker.run_capacity_removal_slices(Instant::now(), Duration::from_secs(20), one_pass);
    crate::gc::HARD_RETRY_BETWEEN_SLICES.with(|flag| flag.set(false));
    run.unwrap();
    let last = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(last.outcome, "lap_unfinished", "{last:#?}");
    assert_eq!(last.run_slices, 1, "{last:#?}");
    assert!(!last.continued, "{last:#?}");
    assert!(broker.steady_removal_hard_retry_pending_for_test());
    assert!(kept.iter().all(|path| path.exists()));
}

/// A worker run takes steady slices back to back while the lap is
/// unfinished and nothing blocks, instead of one slice per run; and a
/// slice that leaves the lap unfinished reports no idle streak however
/// many empty laps came before, since its retry is a minute.
#[test]
fn a_worker_run_keeps_taking_steady_slices_while_the_lap_is_unfinished() {
    // No checkout limit: thirty-four closed checkouts never make pressure.
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let kept = (0..34)
        .map(|index| closed_checkout_with_notes(&mut broker, &format!("run kept {index}")).1)
        .collect::<Vec<_>>();
    // A complete path index, so the short passes go to judging.
    while !broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .is_some_and(|state| state.complete)
    {}
    broker.set_steady_removal_idle_streak_for_test(27);
    // Room for one pass per slice (see the full-empty-lap test), and a
    // short pass, so neither one slice nor the run's first finishes the
    // lap.
    let one_pass = crate::gc::CapacitySliceLimits {
        budget: Duration::from_millis(5_400),
        pass_budget: Duration::from_millis(400),
        ..crate::gc::CapacitySliceLimits::WORKER
    };
    broker
        .run_capacity_removal_slice_with(Instant::now(), one_pass)
        .unwrap();
    let single = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(single.trigger, "steady", "{single:#?}");
    assert_eq!(single.outcome, "lap_unfinished", "{single:#?}");
    assert_eq!(single.idle_streak, 0, "{single:#?}");
    assert_eq!(single.empty_laps, 27, "{single:#?}");
    assert_eq!(single.retry_in_ms, Some(60_000), "{single:#?}");
    assert!(!single.continued, "{single:#?}");

    broker.end_steady_removal_back_off_for_test();
    broker
        .run_capacity_removal_slices(Instant::now(), Duration::from_secs(20), one_pass)
        .unwrap();
    let last = broker.last_capacity_removal_slice().unwrap();
    assert!(last.run_slices >= 2, "{last:#?}");
    assert!(last.continued, "{last:#?}");
    assert_eq!(last.removed, 0, "{last:#?}");
    assert!(kept.iter().all(|path| path.exists()));
}
