//! Worker slices while memory is short.

use super::*;

/// No removal starts under memory pressure: the slice checks the pacer
/// before its first pass and stops, backs off ten minutes, and the next
/// slice of the same worker run does not remove either. The record says
/// memory kept it from selection.
#[test]
fn a_worker_capacity_slice_removes_nothing_under_pressure() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..2)
        .map(|index| closed_landed_checkout(&mut broker, &format!("gated {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    let (scope, clock) = install_scripted_pacer(vec![memory_pressure(true)]);
    let worker_started = Instant::now();
    let first = broker.run_capacity_removal_slice(worker_started);
    let second = broker.run_capacity_removal_slice(worker_started);
    drop(scope);
    assert!(first.unwrap().is_none(), "no pass ran");
    assert!(second.unwrap().is_none(), "the next slice is skipped");
    assert!(worktrees.iter().all(|path| path.exists()));
    assert!(clock.slept.get() > Duration::ZERO, "the pacer paused first");
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("memory_backoff"),
        "{slice:#?}"
    );
    assert_eq!(slice.passes, 0, "{slice:#?}");
    assert_eq!(slice.outcome, "pressure_before_selection", "{slice:#?}");
    assert_eq!(slice.pressure_seen.as_deref(), Some("memory"), "{slice:#?}");
    assert!(slice.memory_wait_ms > 0, "{slice:#?}");
    assert!(!slice.throttled, "{slice:#?}");
    assert!(slice.budget_consumed_by.is_none(), "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(600_000), "{slice:#?}");
    assert!(!broker.capacity_removal_due(now_ms()).unwrap());
}

/// Pressure that starts while a removal is paid for ends the slice after
/// that removal and backs off ten minutes even though it removed one, so
/// the next slice cannot remove again with the pacer's pause budget
/// spent.
#[test]
fn pressure_after_a_removal_backs_off_instead_of_retrying_at_once() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..2)
        .map(|index| closed_landed_checkout(&mut broker, &format!("pressured {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    // Calm for the gate before the first pass and for the check right
    // before Git deletes, then pressure for good.
    let (scope, _clock) = install_scripted_pacer(vec![
        memory_pressure(false),
        memory_pressure(false),
        memory_pressure(true),
    ]);
    let worker_started = Instant::now();
    let first = broker.run_capacity_removal_slice(worker_started);
    let second = broker.run_capacity_removal_slice(worker_started);
    drop(scope);
    let first = first.unwrap().expect("the first slice ran a pass");
    assert_eq!(first.removed.len(), 1, "{first:#?}");
    assert!(second.unwrap().is_none(), "the next slice is skipped");
    assert_eq!(worktrees.iter().filter(|path| path.exists()).count(), 1);
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("memory_backoff"),
        "{slice:#?}"
    );
    assert_eq!(slice.retry_in_ms, Some(600_000), "{slice:#?}");
}

/// With production ordering (a real clock, a slice deadline shorter than
/// the pacer's pause budget) sustained memory pressure still stops the
/// slice as `memory_backoff` with its ten-minute back-off, not as
/// `budget` with a one-minute retry.
#[test]
fn pressure_that_outlasts_a_short_slice_still_backs_off_ten_minutes() {
    use crate::gc::unattended_pacing::{self, Scripted, SystemClock, UnattendedPacer, UnlinkRate};
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, landed) = closed_landed_checkout(&mut broker, "short pressured slice");
    limit_checkouts_to_one(&broker);
    let scope = unattended_pacing::install(UnattendedPacer::new(
        UnlinkRate::Limited(1_000),
        Box::new(SystemClock),
        Box::new(Scripted {
            samples: vec![memory_pressure(true)],
            reads: Default::default(),
        }),
    ));
    let limits = crate::gc::CapacitySliceLimits {
        budget: Duration::from_secs(6),
        ..crate::gc::CapacitySliceLimits::WORKER
    };
    let report = broker.run_capacity_removal_slice_with(Instant::now(), limits);
    drop(scope);
    assert!(report.unwrap().is_none(), "no pass ran");
    assert!(landed.exists());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("memory_backoff"),
        "{slice:#?}"
    );
    assert_eq!(slice.retry_in_ms, Some(600_000), "{slice:#?}");
    assert!(slice.pressure_wait_ms >= 1_000, "{slice:#?}");
    assert!(slice.memory_wait_ms >= 1_000, "{slice:#?}");
    assert_eq!(slice.load_wait_ms, 0, "{slice:#?}");
}

/// Sustained memory pressure stops a steady slice before any pass: no
/// removal, the longer ten-minute retry that a landing does not shorten,
/// and the idle streak is left as it was, not counted as an idle lap.
#[test]
fn sustained_memory_pressure_backs_off_without_growing_the_idle_streak() {
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let (_kept_session, kept) = closed_landed_checkout(&mut broker, "memory keeps notes");
    std::fs::write(kept.join("notes.txt"), "somebody's notes\n").unwrap();
    broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a steady slice runs");
    assert_eq!(broker.last_capacity_removal_slice().unwrap().idle_streak, 1);
    let (session, landed) = closed_landed_checkout(&mut broker, "memory landed");
    record_merged_pull_request(&mut broker, session.id, 410);
    broker.end_steady_removal_back_off_for_test();

    let (scope, _clock) = install_unlimited_scripted_pacer(vec![memory_pressure(true)]);
    let report = broker.run_capacity_removal_slice(Instant::now());
    drop(scope);
    assert!(report.unwrap().is_none(), "no pass ran");
    assert!(landed.exists());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("memory_backoff"),
        "{slice:#?}"
    );
    assert_eq!(slice.outcome, "pressure_before_selection", "{slice:#?}");
    assert_eq!(slice.pressure_seen.as_deref(), Some("memory"), "{slice:#?}");
    assert_eq!(slice.passes, 0, "{slice:#?}");
    assert_eq!(slice.idle_streak, 1, "not an idle lap: {slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(600_000), "{slice:#?}");
    broker.end_steady_removal_back_off_for_test();
    assert!(
        !broker.capacity_removal_due(now_ms()).unwrap(),
        "the memory back-off is a hard retry"
    );
}

/// Memory pressure at the warning level slows a steady slice and never
/// stops it: after a bounded wait it removes exactly one landed
/// checkout, stops `memory_warning_throttled`, and the next slice waits
/// the two-minute gap as a hard retry that the steady minute does not end.
#[test]
fn a_memory_warning_allows_one_removal_then_a_hard_two_minute_gap() {
    let (_owner, _storage, mut broker) =
        landed_lane_fixture(Some("[worktrees]\nmax_checkouts = 0\n"));
    let landed = (0..2)
        .map(|index| {
            let (session, worktree) =
                closed_landed_checkout(&mut broker, &format!("warning {index}"));
            record_merged_pull_request(&mut broker, session.id, 440 + index);
            worktree
        })
        .collect::<Vec<_>>();
    let warning = crate::gc::unattended_pacing::PressureSample {
        memory_elevated: Some(false),
        memory_warning: Some(true),
        load_elevated: Some(false),
    };
    let (scope, clock) = install_unlimited_scripted_pacer(vec![warning]);
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a memory warning never stops a steady slice");
    drop(scope);
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert_eq!(landed.iter().filter(|path| path.exists()).count(), 1);
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("memory_warning_throttled"),
        "{slice:#?}"
    );
    assert!(slice.throttled, "{slice:#?}");
    assert_eq!(slice.pressure_seen.as_deref(), Some("memory"), "{slice:#?}");
    assert_eq!(slice.memory_wait_ms, 0, "no critical pause: {slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(120_000), "{slice:#?}");
    assert!(
        clock.slept.get() < Duration::from_secs(10),
        "bounded waits, not the slice: {slice:#?}"
    );
    broker.end_steady_removal_back_off_for_test();
    assert!(
        !broker.capacity_removal_due(now_ms()).unwrap(),
        "the warning gap is a hard retry"
    );
}

/// Memory pressure and elevated load in the same sample stop a slice as
/// memory pressure: no pass, `memory_backoff`, the ten-minute retry,
/// and no load wait or throttle recorded.
#[test]
fn memory_and_load_in_one_sample_stop_a_slice_as_memory_pressure() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..2)
        .map(|index| closed_landed_checkout(&mut broker, &format!("both {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    let (scope, _clock) = install_unlimited_scripted_pacer(vec![memory_and_load_pressure()]);
    let report = broker.run_capacity_removal_slice(Instant::now());
    drop(scope);
    assert!(report.unwrap().is_none(), "no pass ran");
    assert!(worktrees.iter().all(|path| path.exists()));
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("memory_backoff"),
        "{slice:#?}"
    );
    assert_eq!(slice.outcome, "pressure_before_selection", "{slice:#?}");
    assert_eq!(slice.pressure_seen.as_deref(), Some("memory"), "{slice:#?}");
    assert!(slice.memory_wait_ms > 0, "{slice:#?}");
    assert_eq!(slice.load_wait_ms, 0, "{slice:#?}");
    assert!(!slice.throttled, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(600_000), "{slice:#?}");
    assert!(!broker.capacity_removal_due(now_ms()).unwrap());
}
