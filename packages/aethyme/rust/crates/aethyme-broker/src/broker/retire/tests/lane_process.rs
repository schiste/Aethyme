//! The retirement lane as its own process.

use super::*;

/// Open paths that take most of the window (0.8.122 on the busiest
/// repository: 89 s) no longer leave the laps nothing: each phase gets a
/// floor of the lane's time, and the closed lap still retires.
#[test]
fn a_slow_open_path_resolution_leaves_the_laps_their_share() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "slow open paths", |_| {});
    AFTER_OPEN_PATHS.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(|| {
            std::thread::sleep(Duration::from_secs(7));
        }));
    });

    // A 12-second lane whose open paths take 7 s: the sweep window ends
    // at 8 s, so the old shares (strip to 4 s, closed lap to 6 s) had
    // passed before the laps began.
    let report = broker
        .run_checkout_retirement(Instant::now() + Duration::from_secs(12))
        .unwrap();
    AFTER_OPEN_PATHS.with(|cell| *cell.borrow_mut() = None);

    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(retired_away(&worktree));
    assert!(is_cleaned(&broker, session.id));
}

fn calm_host() -> crate::checkout_trash::HostPressure {
    crate::checkout_trash::HostPressure::default()
}

/// The lane process judges the closed backlog with the same judgement
/// as the worker's laps and ends once both laps reached their end,
/// recording its inspections.
#[test]
fn the_retirement_lane_process_retires_the_backlog_and_ends() {
    let (_owner, _storage, mut broker) = fixture();
    let backlog = (0..2)
        .map(|index| closed(&mut broker, &format!("lane {index}"), |_| {}))
        .collect::<Vec<_>>();
    let host = tempfile::tempdir().unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();

    let lane = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.run_checkout_retirement_lane_process(host.path(), calm_host)
    };

    assert_eq!(lane.end_reason, "backlog_done", "{lane:#?}");
    assert_eq!(lane.examined, 2, "{lane:#?}");
    assert_eq!(lane.retired, 2, "{lane:#?}");
    for (session, worktree) in backlog {
        assert!(retired_away(&worktree));
        assert!(is_cleaned(&broker, session.id));
    }
    assert!(
        recorder
            .attachments()
            .contains_key("checkout_retirement_lane")
    );
    assert!(
        !broker.checkout_retirement_lane_present(host.path()),
        "the lane lock is let go"
    );
    // The daily count includes what the lane process retired, and the
    // worker's next run, which rewrites its own record, keeps it.
    let retired_today = |broker: &crate::Broker| {
        let days = broker.reported_checkout_retirement_progress().strip.days;
        days.values()
            .map(|day| day.checkouts_retired)
            .sum::<usize>()
    };
    assert_eq!(retired_today(&broker), 2);
    run(&mut broker);
    assert_eq!(retired_today(&broker), 2, "counted once");
}

/// A second lane process of the same repository ends at once, and one
/// at critical memory pressure ends before judging anything.
#[test]
fn the_retirement_lane_runs_once_per_repository_and_yields_to_pressure() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, worktree) = closed(&mut broker, "lane bounds", |_| {});
    let host = tempfile::tempdir().unwrap();
    {
        let _held = crate::checkout_trash::try_catchup_lane_lock(
            &broker.checkout_retirement_lane_lock_path(host.path()),
            broker.main_root(),
        )
        .unwrap()
        .expect("lock free");
        assert!(broker.checkout_retirement_lane_present(host.path()));
        assert!(!broker.checkout_retirement_lane_needed(host.path()));
        let lane = broker.run_checkout_retirement_lane_process(host.path(), calm_host);
        assert_eq!(lane.end_reason, "lane_present", "{lane:#?}");
    }

    let lane = broker.run_checkout_retirement_lane_process(host.path(), critical_memory);

    assert_eq!(lane.end_reason, "pressure", "{lane:#?}");
    assert_eq!(lane.examined, 0);
    assert!(worktree.exists());
}

/// A judgement that never had its volume's turn is no verdict: the lap
/// stops there with its own reason and leaves the cursor before that
/// checkout, instead of passing over it and every checkout after it.
#[test]
fn a_missing_volume_turn_stops_the_lap_without_moving_the_cursor() {
    let (_owner, _storage, mut broker) = fixture();
    let (_first, first_worktree) = closed(&mut broker, "turn first", |_| {});
    let (_second, second_worktree) = closed(&mut broker, "turn second", |_| {});
    let host = tempfile::tempdir().unwrap();
    let path = host.path().join("checkout-retirement-volume-1.lock");
    let _held = lane::take_volume_turn(&path, Instant::now() + Duration::from_secs(1))
        .unwrap()
        .expect("free turn");
    // No stored cursor reads as the start of the lap, 0.
    let cursor_before = broker
        .store_ref()
        .meta_get(CHECKOUT_RETIREMENT_CURSOR_KEY)
        .unwrap()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut run = broker
        .begin_checkout_retirement_run(deadline)
        .unwrap()
        .expect("open paths resolve");
    run.volume_turn = Some(path.clone());
    let mut report = CheckoutRetirementReport::default();

    let complete = broker
        .retirement_lap(&mut run, &mut report, false, deadline)
        .unwrap();

    assert!(!complete, "{report:#?}");
    assert_eq!(report.closed_stop, "volume_turn_unavailable", "{report:#?}");
    assert_eq!(
        report.kept.get("volume_turn_unavailable"),
        Some(&1),
        "{report:#?}"
    );
    assert_eq!(
        broker
            .store_ref()
            .meta_get(CHECKOUT_RETIREMENT_CURSOR_KEY)
            .unwrap()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0),
        cursor_before,
        "the cursor stays before the checkout that was not judged"
    );
    assert!(first_worktree.exists() && second_worktree.exists());
}

/// While the lane lock is held (the lane process lives), the worker's
/// run leaves both laps to it; the strip passes still run.
#[test]
fn the_worker_leaves_its_laps_to_a_live_lane_process() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, worktree) = closed(&mut broker, "lane owns laps", |_| {});
    let Some((host_dir, _)) = crate::host_state::resolve_host_state_dir() else {
        return;
    };
    let _lane = crate::checkout_trash::try_catchup_lane_lock(
        &broker.checkout_retirement_lane_lock_path(&host_dir),
        broker.main_root(),
    )
    .unwrap()
    .expect("lock free");

    let report = run(&mut broker);

    assert_eq!(
        report.closed_stop, "not_reached_lane_process",
        "{report:#?}"
    );
    assert_eq!(report.examined, 0, "{report:#?}");
    assert!(worktree.exists());
}

/// Laps left to the live lane process do not keep the worker's
/// retirement timer at its one-minute busy recheck: on Mockup that rerun
/// cost 1,026 worker passes in a week, none of which judged a checkout.
#[test]
fn laps_left_to_the_lane_process_do_not_make_the_run_busy() {
    let mut report = CheckoutRetirementReport::default();
    // A default report has unfinished laps: an ordinary run is busy.
    assert!(retirement_run_busy(&report));
    report.closed_stop = "not_reached_lane_process";
    assert!(!retirement_run_busy(&report), "{report:#?}");
    assert!(retirement_run_busy_ignoring_lane_ownership(&report));
    // Other unfinished work still reschedules soon.
    report.trash.entries_pending = 1;
    assert!(retirement_run_busy(&report), "{report:#?}");
    report.trash.entries_pending = 0;
    report.strip.more_remaining = true;
    assert!(retirement_run_busy(&report), "{report:#?}");
}

/// The run's next due time follows: ten minutes while the lane process
/// owns the laps and nothing else remains, not one.
#[test]
fn a_run_that_left_its_laps_to_the_lane_process_is_next_due_in_ten_minutes() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, _worktree) = closed(&mut broker, "lane owns laps timer", |_| {});
    let Some((host_dir, _)) = crate::host_state::resolve_host_state_dir() else {
        return;
    };
    let _lane = crate::checkout_trash::try_catchup_lane_lock(
        &broker.checkout_retirement_lane_lock_path(&host_dir),
        broker.main_root(),
    )
    .unwrap()
    .expect("lock free");

    let before = crate::clock::epoch_ms();
    let report = run(&mut broker);
    assert_eq!(
        report.closed_stop, "not_reached_lane_process",
        "{report:#?}"
    );
    assert!(
        !retirement_run_has_other_work(&report),
        "the fixture run must have no other work: {report:#?}"
    );
    let due: i64 = broker
        .store_ref()
        .meta_get(CHECKOUT_RETIREMENT_DUE_KEY)
        .unwrap()
        .expect("the run schedules the next one")
        .parse()
        .unwrap();
    assert!(
        due - before >= RETIRE_IDLE_RECHECK_MS,
        "next run due in {} ms",
        due - before
    );
}

/// A waiter's note names it while fresh, and only then.
#[test]
fn a_volume_turn_waiter_note_is_fresh_for_a_second() {
    let host = tempfile::tempdir().unwrap();
    let note = host.path().join("turn.waiting");
    std::fs::write(&note, "pid 42 at 10000\n").unwrap();
    assert_eq!(lane::fresh_waiter(&note, 10_500), Some(42));
    assert_eq!(lane::fresh_waiter(&note, 11_000), None);
    std::fs::write(&note, "garbage").unwrap();
    assert_eq!(lane::fresh_waiter(&note, 10_500), None);
}

/// Lane runs that retire nothing count up (a run that ran no slice
/// leaves the count), and one that retires resets it; the lane's own
/// run records it.
#[test]
fn lane_runs_that_retire_nothing_are_counted_for_status() {
    let idle = lane::RetirementLaneReport {
        examined: 24,
        slices: 5,
        end_reason: "backlog_done",
        ..Default::default()
    };
    let mut record = RetirementLaneRecord::default();
    for _ in 0..RETIRE_LANE_IDLE_ADVICE_AT {
        record = lane::next_lane_record(&record, &idle, 1);
    }
    assert_eq!(record.runs_without_retirement, RETIRE_LANE_IDLE_ADVICE_AT);
    assert_eq!(record.last_examined, 24);
    let no_slice = lane::RetirementLaneReport {
        end_reason: "lane_present",
        ..Default::default()
    };
    assert_eq!(
        lane::next_lane_record(&record, &no_slice, 2).runs_without_retirement,
        RETIRE_LANE_IDLE_ADVICE_AT
    );
    assert_eq!(
        lane::next_lane_record(&record, &no_slice, 2).last_at_ms,
        1,
        "only a run with a slice is a recent one"
    );
    let retired = lane::RetirementLaneReport {
        retired: 1,
        slices: 1,
        ..Default::default()
    };
    assert_eq!(
        lane::next_lane_record(&record, &retired, 3).runs_without_retirement,
        0
    );

    // A run that judged nothing is not repeated until work is signalled
    // after it started, or the idle recheck passes.
    let empty = lane::RetirementLaneReport {
        end_reason: "backlog_done",
        slices: 1,
        elapsed_ms: 500,
        ..Default::default()
    };
    let at = 10_000_000;
    let rested = lane::next_lane_record(&record, &empty, at);
    assert!(rested.nothing_new(at - 501, at + 1));
    assert!(!rested.nothing_new(at - 500, at + 1), "signalled meanwhile");
    assert!(!rested.nothing_new(0, at + RETIRE_IDLE_RECHECK_MS));
    assert!(!rested.nothing_new(0, at - 1), "the clock went back");
    for left in [
        lane::RetirementLaneReport {
            examined: 1,
            ..empty.clone()
        },
        lane::RetirementLaneReport {
            end_reason: "cap",
            ..empty.clone()
        },
    ] {
        let record = lane::next_lane_record(&record, &left, at);
        assert!(!record.nothing_new(0, at + 1), "{left:#?}");
    }

    let (_owner, _storage, mut broker) = fixture();
    let host = tempfile::tempdir().unwrap();
    let lane = broker.run_checkout_retirement_lane_process(host.path(), calm_host);
    assert_eq!(lane.retired, 0, "{lane:#?}");
    let stored = broker.checkout_retirement_lane_record();
    assert_eq!(stored.last_end_reason, lane.end_reason);
    // Only a run with a slice sets the time.
    assert_eq!(stored.last_at_ms > 0, lane.slices > 0, "{lane:#?}");
}

/// A turn lock that cannot be opened is not a held one: the lane ends
/// `error` after its first slice, counted as a run that retired nothing.
#[test]
fn a_turn_lock_that_cannot_be_opened_ends_the_lane() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, worktree) = closed(&mut broker, "no turn lock", |_| {});
    let host = tempfile::tempdir().unwrap();
    let pool = broker
        .require_bound_repository_worktree_root("test")
        .unwrap();
    // A directory where the lock file belongs.
    std::fs::create_dir(host.path().join(format!(
        "checkout-retirement-volume-{}.lock",
        lane::volume_key(&pool)
    )))
    .unwrap();

    let lane = broker.run_checkout_retirement_lane_process(host.path(), calm_host);

    assert_eq!(lane.end_reason, "error", "{lane:#?}");
    assert_eq!(lane.slices, 1, "{lane:#?}");
    assert!(worktree.exists());
    let record = broker.checkout_retirement_lane_record();
    assert_eq!(record.runs_without_retirement, 1);
}
