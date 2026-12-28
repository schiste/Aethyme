//! When a worker slice stops, backs off or goes on.

use super::*;

/// A capacity slice that ran out of time with the lap unfinished but
/// moved it forward comes back within twenty seconds, in time for the
/// same worker run's next cache-pass slice; only a lap that ended, or
/// could not move, earns the ten-minute back-off.
#[test]
fn an_unfinished_capacity_lap_retries_soon_and_a_finished_one_backs_off() {
    assert_eq!(capacity_removal_retry_ms(1, false, true, true, true), None);
    assert_eq!(
        capacity_removal_retry_ms(0, true, true, true, true),
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)
    );
    assert_eq!(
        capacity_removal_retry_ms(0, false, true, true, true),
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS)
    );
    assert_eq!(
        ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS,
        20_000
    );
    assert_eq!(
        capacity_removal_retry_ms(0, false, true, false, true),
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS),
        "a lap that could not move must not spin every minute"
    );
    assert_eq!(
        capacity_removal_retry_ms(0, false, false, true, true),
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS)
    );
}

/// An inventory that stays unavailable without progress backs off like a
/// slice that never reached selection; one that progressed does not, and
/// retries within a minute.
#[test]
fn an_unavailable_inventory_backs_off_only_without_progress() {
    assert!(slice_made_no_progress(0, true, true, false));
    assert!(!slice_made_no_progress(0, true, true, true));
    assert_eq!(
        capacity_removal_retry_ms(0, false, true, true, true),
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS),
        "progress toward the inventory retries soon"
    );
    assert!(slice_made_no_progress(0, false, false, false));
    assert!(!slice_made_no_progress(1, true, true, false));
    assert!(!slice_made_no_progress(0, true, false, false));
}

/// A slice with allowance left stops for lack of budget first, then for
/// a waiting foreground command, and reads the waiter only when it
/// would otherwise run another pass.
#[test]
fn a_capacity_slice_stops_for_budget_or_a_foreground_waiter() {
    let enough = ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE;
    let short = enough - Duration::from_millis(1);
    assert_eq!(
        capacity_slice_stop_before_pass(short, || unreachable!("not read")),
        Some(CapacitySliceStop::Budget)
    );
    assert_eq!(
        capacity_slice_stop_before_pass(enough, || true),
        Some(CapacitySliceStop::YieldedToForeground)
    );
    assert_eq!(capacity_slice_stop_before_pass(enough, || false), None);
}

/// The worker's slice: more removals than the old four, a budget that
/// fits several paced removals, a bound on passes that remove nothing,
/// and a pass budget no longer than a cache pass's.
#[test]
fn the_worker_slice_limits_bound_the_lock_and_allow_a_backlog() {
    let limits = CapacitySliceLimits::WORKER;
    assert_eq!(limits.removals, 12);
    assert_eq!(limits.kept_only_passes, 4);
    assert_eq!(limits.budget, Duration::from_secs(120));
    assert!(limits.pass_budget <= ARTIFACT_WORKER_CACHE_PASS_SLICE);
    assert!(limits.pass_budget < GC_LOCK_FOREGROUND_WAIT);
    for stop in CapacitySliceStop::ALL {
        assert!(stop.telemetry_phase().ends_with(stop.as_str()), "{stop:?}");
    }
}

/// After a pass in which Git deleted, the lock stays free at least as
/// long as the pass held it, so a removing slice holds the GC lock at
/// most half the time. After a pass that only judged it stays free just
/// long enough for a waiting command's poll: a 22-second judging pass no
/// longer costs a 22-second sleep.
#[test]
fn the_gc_lock_gap_is_long_only_after_a_pass_that_deleted() {
    assert_eq!(
        capacity_lock_gap(Duration::from_secs(13), true),
        Duration::from_secs(13)
    );
    assert_eq!(
        capacity_lock_gap(Duration::from_millis(10), true),
        ARTIFACT_WORKER_GC_LOCK_YIELD
    );
    assert_eq!(
        capacity_lock_gap(Duration::from_secs(22), false),
        ARTIFACT_WORKER_GC_LOCK_YIELD
    );
    assert_eq!(
        capacity_lock_gap(Duration::from_millis(10), false),
        ARTIFACT_WORKER_GC_LOCK_YIELD
    );
}

/// A worker run takes another steady slice only after one that ran
/// passes and stopped for its own time or removal allowance with the
/// lap unfinished; pressure, a foreground waiter, a held lock, failures,
/// the end of the lap and the pressure trigger all end its slices.
#[test]
fn only_an_unfinished_unblocked_steady_slice_continues() {
    let base = CapacitySliceSummary {
        trigger: CheckoutRemovalTrigger::Steady,
        stop: CapacitySliceStop::Budget,
        lap_unfinished: true,
        inventory_unavailable: false,
        selection_ran: true,
        blocked: false,
    };
    assert!(steady_slice_may_continue(&base));
    for stop in [CapacitySliceStop::Cap, CapacitySliceStop::KeptOnlyLimit] {
        assert!(
            steady_slice_may_continue(&CapacitySliceSummary { stop, ..base }),
            "{stop:?}"
        );
    }
    for stop in CapacitySliceStop::ALL.into_iter().filter(|stop| {
        !matches!(
            stop,
            CapacitySliceStop::Budget | CapacitySliceStop::Cap | CapacitySliceStop::KeptOnlyLimit
        )
    }) {
        assert!(
            !steady_slice_may_continue(&CapacitySliceSummary { stop, ..base }),
            "{stop:?}"
        );
    }
    for summary in [
        CapacitySliceSummary {
            trigger: CheckoutRemovalTrigger::Pressure,
            ..base
        },
        CapacitySliceSummary {
            lap_unfinished: false,
            ..base
        },
        CapacitySliceSummary {
            inventory_unavailable: true,
            ..base
        },
        CapacitySliceSummary {
            selection_ran: false,
            ..base
        },
        CapacitySliceSummary {
            blocked: true,
            ..base
        },
    ] {
        assert!(!steady_slice_may_continue(&summary), "{summary:?}");
    }
}

/// Retirement gets up to its run budget and never less than its reserve,
/// however much of the run checkout removal used or overran.
#[test]
fn retirement_keeps_its_share_whatever_removal_used() {
    assert_eq!(
        worker_retirement_run_budget(ARTIFACT_SWEEP_WORKER_MAX_DURATION),
        SESSION_RETIREMENT_WORKER_RUN_BUDGET
    );
    assert_eq!(
        worker_retirement_run_budget(Duration::from_secs(45)),
        Duration::from_secs(45)
    );
    for overran in [Duration::ZERO, Duration::from_secs(3)] {
        assert_eq!(
            worker_retirement_run_budget(overran),
            SESSION_RETIREMENT_WORKER_RESERVE
        );
    }
}

/// Capacity slices leave the cache lane at least 90 s of every run in
/// which it is due, and may use the whole run otherwise.
#[test]
fn capacity_slices_leave_the_cache_lane_its_minimum_share() {
    let lane = artifact_worker_cache_lane_duration(false, false, false);
    let allowance = capacity_allowance_per_run(Some(lane));
    assert_eq!(allowance + ARTIFACT_WORKER_CACHE_LANE_MIN, lane);
    assert_eq!(ARTIFACT_WORKER_CACHE_LANE_MIN, Duration::from_secs(90));
    assert_eq!(
        capacity_allowance_per_run(None),
        ARTIFACT_SWEEP_WORKER_MAX_DURATION
    );
    // A busy lane can leave nothing for capacity removal, never less
    // than the minimum for the cache.
    assert_eq!(
        capacity_allowance_per_run(Some(Duration::from_secs(60))),
        Duration::ZERO
    );
}

/// The stop overrides the lap-based retry: memory pressure backs off
/// ten minutes even after removals, a load-throttled slice keeps the
/// lap-based cadence but waits at least the throttle gap, a failure a
/// minute, a kept-only lap at least a minute, and an unpaid pacer wait
/// is waited before the next slice.
#[test]
fn a_slices_stop_sets_a_real_back_off() {
    let ten_minutes = Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS);
    assert_eq!(ten_minutes, Some(600_000));
    let zero = Duration::ZERO;
    assert_eq!(
        capacity_stop_retry_ms(CapacitySliceStop::MemoryBackoff, None, 3, 0, zero),
        ten_minutes
    );
    assert_eq!(ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS, 30_000);
    assert_eq!(
        capacity_stop_retry_ms(CapacitySliceStop::LoadThrottled, None, 1, 0, zero),
        Some(ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS),
        "a throttled pressure slice that removed one waits the throttle gap"
    );
    assert_eq!(
        capacity_stop_retry_ms(CapacitySliceStop::LoadThrottled, Some(60_000), 1, 0, zero),
        Some(60_000),
        "a throttled steady slice keeps the steady minute"
    );
    // Memory at the warning level throttles with the long gap, never
    // the ten-minute critical back-off, and a removal does not clear it.
    assert_eq!(ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS, 120_000);
    assert_eq!(
        capacity_stop_retry_ms(CapacitySliceStop::MemoryWarningThrottled, None, 1, 0, zero),
        Some(ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS)
    );
    assert_eq!(
        capacity_stop_retry_ms(
            CapacitySliceStop::MemoryWarningThrottled,
            Some(60_000),
            1,
            0,
            zero
        ),
        Some(ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS)
    );
    assert_eq!(
        capacity_stop_retry_ms(CapacitySliceStop::Cap, None, 1, 0, zero),
        None,
        "without load a pressure slice that removed runs again at once"
    );
    // Pressure that kept a slice from selection: memory waits ten
    // minutes, load a minute but only when the load wait is what left
    // too little for a pass; a slice that reached selection, saw no
    // pressure, spent its budget before the pressure check or failed is
    // not pressure-blocked.
    let load = SlicePressure {
        memory: false,
        load: true,
    };
    let enough = Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE);
    let blocked = |removed, selection_ran, stop, remaining_at_check, pressure| {
        capacity_slice_blocked_by_pressure(
            removed,
            selection_ran,
            stop,
            remaining_at_check,
            pressure,
        )
        .map(pressure_blocked_retry_ms)
    };
    use CapacitySliceStop::{Budget, Failed, MemoryBackoff};
    assert_eq!(
        blocked(0, false, MemoryBackoff, enough, SlicePressure::default()),
        ten_minutes
    );
    assert_eq!(blocked(0, false, MemoryBackoff, None, load), ten_minutes);
    assert_eq!(blocked(0, false, Budget, enough, load), Some(60_000));
    // The budget ran out on counting or other pre-selection work: the
    // slice never reached the pressure check, or reached it with less
    // than a minimum slice left, whatever load it saw.
    assert_eq!(blocked(0, false, Budget, None, load), None);
    assert_eq!(
        blocked(
            0,
            false,
            Budget,
            Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE - Duration::from_millis(1)),
            load
        ),
        None
    );
    // A pass that failed under load is a failure, not pressure.
    assert_eq!(blocked(0, false, Failed, enough, load), None);
    assert_eq!(blocked(0, true, Budget, enough, load), None);
    assert_eq!(blocked(1, false, Budget, enough, load), None);
    assert_eq!(
        blocked(0, false, Budget, enough, SlicePressure::default()),
        None
    );
    assert_eq!(load.as_str(), Some("load"));
    assert_eq!(SlicePressure::default().as_str(), None);
    assert_eq!(
        SlicePressure {
            memory: true,
            load: true
        }
        .as_str(),
        Some("memory_and_load")
    );
    assert_eq!(
        capacity_stop_retry_ms(CapacitySliceStop::RemovalFailures, None, 1, 0, zero),
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS)
    );
    assert_eq!(
        capacity_stop_retry_ms(CapacitySliceStop::Failed, None, 2, 0, zero),
        Some(60_000)
    );
    // Removed nothing but kept checkouts at the last step: at least a
    // minute, whatever stopped the slice.
    let lap = Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS);
    for stop in [
        CapacitySliceStop::KeptOnlyLimit,
        CapacitySliceStop::NothingSelected,
        CapacitySliceStop::Budget,
    ] {
        assert_eq!(
            capacity_stop_retry_ms(stop, lap, 0, 2, zero),
            Some(60_000),
            "{stop:?}"
        );
    }
    assert_eq!(
        capacity_stop_retry_ms(CapacitySliceStop::NothingSelected, lap, 0, 0, zero),
        lap
    );
    assert_eq!(
        capacity_stop_retry_ms(CapacitySliceStop::KeptOnlyLimit, None, 1, 4, zero),
        None
    );
    assert_eq!(
        capacity_stop_retry_ms(
            CapacitySliceStop::SliceDeadline,
            None,
            1,
            0,
            Duration::from_millis(9_000)
        ),
        Some(9_000)
    );
    assert_eq!(
        capacity_stop_retry_ms(CapacitySliceStop::Cap, None, 12, 0, zero),
        None
    );
}

/// A worker run's tally adds up its own slices and starts over for the
/// next run; its duty cycle is a whole percent of the run's wall time.
#[test]
fn a_worker_run_tally_counts_its_own_slices() {
    let run = Instant::now();
    let second = Duration::from_secs(1);
    let first = tally_worker_run_slice(run, 1, second, second * 3);
    assert_eq!((first.slices, first.removed), (1, 1));
    let both = tally_worker_run_slice(run, 0, second, second);
    assert_eq!((both.slices, both.removed), (2, 1));
    assert_eq!((both.deleting, both.waiting), (second * 2, second * 4));
    let next_run = run + Duration::from_millis(1);
    let fresh = tally_worker_run_slice(next_run, 2, Duration::ZERO, second);
    assert_eq!((fresh.slices, fresh.removed), (1, 2));
    assert_eq!(percent_of(second, second * 4), 25);
    assert_eq!(percent_of(second * 5, second * 4), 100);
    assert_eq!(percent_of(second, Duration::ZERO), 0);
}

/// Steady removal waits a minute after a removal, briefly after a held
/// lock, and 5, 10, 20, then at most 30 minutes after slices in a row
/// that removed nothing.
#[test]
fn steady_removal_backs_off_on_a_ladder_and_keeps_its_smaller_limits() {
    assert_eq!(steady_removal_retry_ms(1, false, true, 3), 60_000);
    assert_eq!(
        steady_removal_retry_ms(0, true, true, 3),
        ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS
    );
    let ladder = (1..=6)
        .map(|streak| steady_removal_retry_ms(0, false, true, streak) / 60_000)
        .collect::<Vec<_>>();
    assert_eq!(ladder, vec![5, 10, 20, 30, 30, 30]);
    // An unfinished lap that moved: a minute, whatever the streak.
    for streak in 1..=6 {
        assert_eq!(steady_removal_retry_ms(0, false, false, streak), 60_000);
    }
    let steady = CapacitySliceLimits::WORKER.for_trigger(CheckoutRemovalTrigger::Steady);
    assert_eq!(steady.removals, 4);
    assert_eq!(steady.kept_only_passes, 2);
    assert_eq!(steady.budget, Duration::from_secs(60));
    assert_eq!(steady.pass_budget, CapacitySliceLimits::WORKER.pass_budget);
    assert_eq!(
        CapacitySliceLimits::WORKER.for_trigger(CheckoutRemovalTrigger::Pressure),
        CapacitySliceLimits::WORKER,
        "pressure keeps the capacity limits"
    );
    // A pacer back-off or repeated failed removals still wait ten minutes.
    assert_eq!(
        capacity_stop_retry_ms(
            CapacitySliceStop::RemovalFailures,
            Some(steady_removal_retry_ms(0, false, true, 1)),
            0,
            0,
            Duration::ZERO,
        ),
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS)
    );
}

/// A steady pass that selected nothing goes on while it moved the lap
/// or judged something, stops at the end of the lap, and stops when it
/// moved nothing; only a finished (or stuck) lap counts as idle.
#[test]
fn a_steady_pass_that_moved_the_lap_is_progress_not_an_empty_slice() {
    assert_eq!(steady_pass_continues(false, true, 0), None);
    assert_eq!(steady_pass_continues(false, false, 9), None);
    assert_eq!(
        steady_pass_continues(true, true, 9),
        Some(CapacitySliceStop::LapComplete)
    );
    assert_eq!(
        steady_pass_continues(false, false, 0),
        Some(CapacitySliceStop::NothingSelected)
    );
    assert!(!steady_slice_lap_idle(false, true), "unfinished and moving");
    assert!(steady_slice_lap_idle(true, true), "the lap ended");
    assert!(steady_slice_lap_idle(false, false), "nothing moved");
}

#[test]
fn a_slice_reaches_selection_only_by_a_pass_or_a_held_lock() {
    assert!(!capacity_slice_selection_ran(0, false));
    assert!(capacity_slice_selection_ran(1, false));
    assert!(capacity_slice_selection_ran(0, true));
}

/// Slices that keep running out of time before selection back off
/// instead of counting checkouts every minute forever.
#[test]
fn repeated_out_of_time_slices_back_off_to_ten_minutes() {
    assert_eq!(out_of_time_retry_ms(1), 60_000);
    assert_eq!(out_of_time_retry_ms(2), 120_000);
    assert_eq!(out_of_time_retry_ms(3), 240_000);
    assert_eq!(out_of_time_retry_ms(4), 480_000);
    assert_eq!(
        out_of_time_retry_ms(5),
        ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS
    );
    assert_eq!(
        out_of_time_retry_ms(40),
        ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS
    );
}

/// A slice whose budget ran out before one removal pass started judged
/// nothing, so it must come back within a minute, never after the
/// ten-minute "nothing removable" back-off, even with an incomplete index
/// and no progress.
#[test]
fn a_slice_that_ran_out_of_time_before_selection_retries_soon() {
    assert_eq!(
        capacity_removal_retry_ms(0, false, true, false, false),
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS)
    );
    assert_eq!(
        capacity_removal_retry_ms(0, false, false, false, false),
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS)
    );
}
