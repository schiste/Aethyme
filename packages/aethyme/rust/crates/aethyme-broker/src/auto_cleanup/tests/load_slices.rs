//! Worker slices while load is high.

use super::*;

/// A busy machine's normal state, load far above the core count with
/// memory fine, throttles steady removal and never stops it: after a
/// bounded wait the slice removes one landed checkout, says it ran
/// throttled because of load, keeps the idle streak, and the next slice
/// is due at the normal minute rather than a ten-minute back-off.
#[test]
fn sustained_load_still_removes_a_landed_checkout_per_steady_slice() {
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let landed = (0..2)
        .map(|index| {
            let (session, worktree) =
                closed_landed_checkout(&mut broker, &format!("loaded {index}"));
            record_merged_pull_request(&mut broker, session.id, 400 + index);
            worktree
        })
        .collect::<Vec<_>>();
    let (scope, clock) = install_unlimited_scripted_pacer(vec![load_pressure(true)]);
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("load never stops a steady slice");
    assert_eq!(
        report.removed.len(),
        1,
        "one removal under load: {report:#?}"
    );
    assert_eq!(landed.iter().filter(|path| path.exists()).count(), 1);
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "steady", "{slice:#?}");
    assert_eq!(slice.outcome, "removed", "{slice:#?}");
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("load_throttled"),
        "{slice:#?}"
    );
    assert!(slice.throttled, "{slice:#?}");
    assert_eq!(slice.pressure_seen.as_deref(), Some("load"), "{slice:#?}");
    assert_eq!(slice.memory_wait_ms, 0, "{slice:#?}");
    assert!(
        slice.load_wait_ms >= 5_000,
        "the bounded gate wait: {slice:#?}"
    );
    assert!(
        clock.slept.get() < Duration::from_secs(10),
        "bounded waits, not the slice: {slice:#?}"
    );
    assert_eq!(slice.idle_streak, 0, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(60_000), "{slice:#?}");
    // No hard back-off: once the minute passes the next slice is due and
    // removes the other landed checkout, still under load.
    broker.end_steady_removal_back_off_for_test();
    assert!(broker.capacity_removal_due(now_ms()).unwrap());
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("the next slice runs");
    drop(scope);
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(landed.iter().all(|path| !path.exists()));
}

/// Load that clears during the bounded wait leaves a normal slice: it
/// is not throttled and removes every landed checkout its allowance
/// covers, while still reporting the load it waited for.
#[test]
fn load_that_clears_mid_wait_leaves_a_normal_steady_slice() {
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let landed = (0..2)
        .map(|index| {
            let (session, worktree) =
                closed_landed_checkout(&mut broker, &format!("clearing {index}"));
            record_merged_pull_request(&mut broker, session.id, 420 + index);
            worktree
        })
        .collect::<Vec<_>>();
    let (scope, _clock) = install_unlimited_scripted_pacer(vec![
        load_pressure(true),
        load_pressure(true),
        load_pressure(false),
    ]);
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a steady slice runs");
    drop(scope);
    assert_eq!(report.removed.len(), 2, "{report:#?}");
    assert!(landed.iter().all(|path| !path.exists()));
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert!(!slice.throttled, "{slice:#?}");
    assert_ne!(slice.stop_reason.as_deref(), Some("load_throttled"));
    assert_eq!(slice.pressure_seen.as_deref(), Some("load"), "{slice:#?}");
    assert_eq!(slice.load_wait_ms, 2_000, "{slice:#?}");
}

/// At the checkout limit, sustained load cannot starve removal and
/// cannot run it back to back either: each pressure slice removes one
/// checkout after its bounded wait, then the next slice waits the
/// 30-second throttle gap (not the ten-minute back-off, and not at once,
/// even within the same worker run), and once it passes the next slice
/// removes the next checkout. The records count the run's slices and
/// removals and its time split.
#[test]
fn capacity_pressure_makes_progress_under_sustained_load() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..3)
        .map(|index| closed_landed_checkout(&mut broker, &format!("at limit {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    let (scope, _clock) = install_unlimited_scripted_pacer(vec![load_pressure(true)]);
    let worker_started = Instant::now();
    for slice_number in 1..=2 {
        let report = broker
            .run_capacity_removal_slice(worker_started)
            .unwrap()
            .expect("load never stops a pressure slice");
        assert_eq!(report.removed.len(), 1, "{report:#?}");
        let slice = broker.last_capacity_removal_slice().unwrap();
        assert_eq!(slice.trigger, "pressure", "{slice:#?}");
        assert_eq!(
            slice.stop_reason.as_deref(),
            Some("load_throttled"),
            "{slice:#?}"
        );
        assert!(slice.throttled, "{slice:#?}");
        assert_eq!(slice.retry_in_ms, Some(30_000), "{slice:#?}");
        assert_eq!(slice.throttle_gap_ms, 30_000, "{slice:#?}");
        assert_eq!(slice.run_slices, slice_number, "{slice:#?}");
        assert_eq!(slice.run_removed, slice_number, "{slice:#?}");
        assert!(slice.run_elapsed_ms >= slice.elapsed_ms, "{slice:#?}");
        assert!(
            slice.run_deleting_ms + slice.run_waiting_ms <= slice.run_elapsed_ms + 1,
            "{slice:#?}"
        );
        assert!(
            slice.run_deleting_pct + slice.run_waiting_pct <= 100,
            "{slice:#?}"
        );
        assert_eq!(
            worktrees.iter().filter(|path| path.exists()).count(),
            3 - slice_number
        );
        // The gap holds within the worker run and across broker opens.
        assert!(!broker.capacity_removal_due(now_ms()).unwrap());
        assert!(
            broker
                .run_capacity_removal_slice(worker_started)
                .unwrap()
                .is_none(),
            "no slice inside the throttle gap"
        );
        assert_eq!(
            worktrees.iter().filter(|path| path.exists()).count(),
            3 - slice_number
        );
        broker.end_capacity_removal_back_off_for_test();
        assert!(broker.capacity_removal_due(now_ms()).unwrap());
    }
    drop(scope);
}

/// Without load a pressure slice that removed still lets the next one
/// run at once: the throttle gap is load's alone.
#[test]
fn without_load_a_pressure_slice_that_removed_applies_no_throttle_gap() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..3)
        .map(|index| closed_landed_checkout(&mut broker, &format!("calm {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    let (scope, _clock) = install_unlimited_scripted_pacer(vec![load_pressure(false)]);
    let report = broker
        .run_capacity_removal_slice_with(Instant::now(), slice_allowing(1))
        .unwrap()
        .expect("pressure runs a slice");
    drop(scope);
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert_eq!(worktrees.iter().filter(|path| path.exists()).count(), 2);
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.stop_reason.as_deref(), Some("cap"), "{slice:#?}");
    assert!(!slice.throttled, "{slice:#?}");
    assert_eq!(slice.throttle_gap_ms, 0, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, None, "{slice:#?}");
    assert!(broker.capacity_removal_due(now_ms()).unwrap());
}

/// The first removal a load-throttled steady slice makes resets even a
/// long stale idle streak to 0, so the next slice comes a minute later
/// instead of after the idle ladder's longest wait.
#[test]
fn a_throttled_removal_resets_a_stale_idle_streak() {
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let (session, landed) = closed_landed_checkout(&mut broker, "stale streak");
    record_merged_pull_request(&mut broker, session.id, 430);
    broker.set_steady_removal_idle_streak_for_test(26);
    let (scope, _clock) = install_unlimited_scripted_pacer(vec![load_pressure(true)]);
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a steady slice runs under load");
    drop(scope);
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!landed.exists());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "steady", "{slice:#?}");
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("load_throttled"),
        "{slice:#?}"
    );
    assert_eq!(slice.idle_streak, 0, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(60_000), "{slice:#?}");
    assert_eq!(
        slice.throttle_gap_ms, 0,
        "the steady minute already exceeds the gap: {slice:#?}"
    );
}

/// Under sustained load a slice whose budget ran out before its first
/// pressure check (counting and the other pre-selection work) is out of
/// time, not pressure-blocked: it names what used the budget and its
/// retries escalate (1, then 2 minutes) instead of staying at one.
#[test]
fn under_sustained_load_a_slice_out_of_time_before_selection_keeps_its_streak() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..2)
        .map(|index| closed_landed_checkout(&mut broker, &format!("short {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    // Exactly the minimum slice: the slice starts, and whatever counting
    // takes leaves less than a minimum slice for the first pass.
    let limits = crate::gc::CapacitySliceLimits {
        budget: Duration::from_secs(5),
        ..crate::gc::CapacitySliceLimits::WORKER
    };
    let (scope, _clock) = install_unlimited_scripted_pacer(vec![load_pressure(true)]);
    for expected_retry in [60_000, 120_000] {
        let report = broker.run_capacity_removal_slice_with(Instant::now(), limits);
        assert!(report.unwrap().is_none(), "no pass ran");
        let slice = broker.last_capacity_removal_slice().unwrap();
        assert_eq!(slice.stop_reason.as_deref(), Some("budget"), "{slice:#?}");
        assert_eq!(slice.passes, 0, "{slice:#?}");
        assert_eq!(slice.outcome, "out_of_time_before_selection", "{slice:#?}");
        assert!(slice.budget_consumed_by.is_some(), "{slice:#?}");
        assert_eq!(slice.retry_in_ms, Some(expected_retry), "{slice:#?}");
        broker.end_capacity_removal_back_off_for_test();
    }
    drop(scope);
    assert!(worktrees.iter().all(|path| path.exists()));
}

/// Under sustained load a removal pass that fails before it removes
/// anything stays a failure: stop `failed`, the out-of-time outcome
/// with its escalating retry, never `pressure_before_selection` because
/// the slice also waited for load.
#[test]
fn under_sustained_load_a_failed_pass_is_not_pressure_blocked() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..2)
        .map(|index| closed_landed_checkout(&mut broker, &format!("failing {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    // A directory where the GC lock file belongs, too old to be a lock
    // being written: taking the GC lock fails with an I/O error.
    let lock = broker.main_root().join(".aethyme/gc.lock");
    std::fs::create_dir(&lock).unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(60);
    std::fs::File::open(&lock)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let (scope, _clock) = install_unlimited_scripted_pacer(vec![load_pressure(true)]);
    for expected_retry in [60_000, 120_000] {
        let report = broker.run_capacity_removal_slice(Instant::now());
        assert!(report.is_err(), "the pass failed: {report:?}");
        let slice = broker.last_capacity_removal_slice().unwrap();
        assert_eq!(slice.stop_reason.as_deref(), Some("failed"), "{slice:#?}");
        assert_eq!(slice.passes, 0, "{slice:#?}");
        assert!(slice.throttled, "the slice did see load: {slice:#?}");
        assert_eq!(slice.outcome, "out_of_time_before_selection", "{slice:#?}");
        assert!(slice.budget_consumed_by.is_some(), "{slice:#?}");
        assert_eq!(slice.retry_in_ms, Some(expected_retry), "{slice:#?}");
        broker.end_capacity_removal_back_off_for_test();
    }
    drop(scope);
    assert!(worktrees.iter().all(|path| path.exists()));
}

/// A slice that reached its pressure check with at least the minimum
/// slice left but whose bounded load wait (on a real clock) left too
/// little for a pass is genuinely blocked by load: outcome
/// `pressure_before_selection`, a one-minute retry.
#[test]
fn a_slice_the_load_wait_left_without_a_pass_is_pressure_blocked() {
    use crate::gc::unattended_pacing::{self, Scripted, SystemClock, UnattendedPacer, UnlinkRate};
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, landed) = closed_landed_checkout(&mut broker, "load blocked");
    limit_checkouts_to_one(&broker);
    let scope = unattended_pacing::install(UnattendedPacer::new(
        UnlinkRate::Unlimited,
        Box::new(SystemClock),
        Box::new(Scripted {
            samples: vec![load_pressure(true)],
            reads: Default::default(),
        }),
    ));
    // Seven seconds: the check is reached with more than the 5-second
    // minimum slice left (counting takes far less than two seconds),
    // and its 5-second load wait leaves less.
    let limits = crate::gc::CapacitySliceLimits {
        budget: Duration::from_secs(7),
        ..crate::gc::CapacitySliceLimits::WORKER
    };
    let report = broker.run_capacity_removal_slice_with(Instant::now(), limits);
    drop(scope);
    assert!(report.unwrap().is_none(), "no pass ran");
    assert!(landed.exists());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.stop_reason.as_deref(), Some("budget"), "{slice:#?}");
    assert_eq!(slice.passes, 0, "{slice:#?}");
    assert_eq!(slice.outcome, "pressure_before_selection", "{slice:#?}");
    assert_eq!(slice.pressure_seen.as_deref(), Some("load"), "{slice:#?}");
    assert!(slice.load_wait_ms >= 1_000, "{slice:#?}");
    assert!(slice.budget_consumed_by.is_none(), "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(60_000), "{slice:#?}");
}

/// A pacer wait the slice's end cuts short stops the slice as
/// `slice_deadline`, and the next slice waits at least what is owed.
#[test]
fn a_pacer_wait_cut_by_the_slice_end_is_owed_by_the_next_slice() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..2)
        .map(|index| closed_landed_checkout(&mut broker, &format!("owed {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    let (scope, _clock) = install_scripted_pacer(vec![memory_pressure(false)]);
    let limits = crate::gc::CapacitySliceLimits {
        budget: Duration::from_secs(6),
        ..crate::gc::CapacitySliceLimits::WORKER
    };
    let report = broker.run_capacity_removal_slice_with(Instant::now(), limits);
    drop(scope);
    let report = report.unwrap().expect("a pass ran");
    // An unmeasured checkout is charged 10,000 entries: 10 s at the
    // default rate, longer than the 6 s slice.
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert_eq!(worktrees.iter().filter(|path| path.exists()).count(), 1);
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("slice_deadline"),
        "{slice:#?}"
    );
    assert!(slice.pacer_unpaid_ms > 0, "{slice:#?}");
    assert!(
        slice
            .retry_in_ms
            .is_some_and(|wait| wait >= i64::try_from(slice.pacer_unpaid_ms).unwrap()),
        "{slice:#?}"
    );
    assert!(!broker.capacity_removal_due(now_ms()).unwrap());
}
