//! How a run divides its time between laps.

use super::*;

/// An incomplete open-file observation that used its whole budget ran
/// out of time (retried longer); one that ended early was refused.
#[test]
fn an_incomplete_observation_is_judged_by_its_duration() {
    let budget = Duration::from_secs(10);
    assert_eq!(
        process_use_failure(Duration::from_millis(10_400), budget),
        ProcessUseFailure::TimedOut
    );
    assert_eq!(
        process_use_failure(Duration::from_millis(9_000), budget),
        ProcessUseFailure::TimedOut
    );
    assert_eq!(
        process_use_failure(Duration::from_millis(300), budget),
        ProcessUseFailure::Refused
    );
}

/// A folder with no usable Git registration still gets a keep key (its
/// own modification time), so its keep can be remembered.
#[test]
fn an_unregistered_folder_has_a_keep_key() {
    let folder = tempfile::tempdir().unwrap();
    let key = checkout_keep_key(folder.path()).expect("a key");
    assert!(key.starts_with("unregistered:"), "{key}");
}

/// One judgement at a time per volume: a turn held elsewhere is waited
/// for until the deadline, then given up.
#[test]
fn a_volume_turn_held_elsewhere_is_waited_for_then_given_up() {
    let host = tempfile::tempdir().unwrap();
    let path = host.path().join("checkout-retirement-volume-1.lock");
    let held = lane::take_volume_turn(&path, Instant::now() + Duration::from_secs(1))
        .unwrap()
        .expect("free turn");
    let started = Instant::now();
    assert!(
        lane::take_volume_turn(&path, Instant::now() + Duration::from_millis(600))
            .unwrap()
            .is_none()
    );
    assert!(started.elapsed() >= Duration::from_millis(300));
    drop(held);
    assert!(
        lane::take_volume_turn(&path, Instant::now() + Duration::from_secs(1))
            .unwrap()
            .is_some()
    );
}

/// Open paths may use the window less the closed lap's floor (never less
/// than a third): 0.8.141 lost 80 s and 63 s resolutions to a fixed 60 s.
#[test]
fn open_paths_may_use_the_window_less_the_closed_lap_floor() {
    let window = Duration::from_secs(180);
    assert_eq!(
        open_paths_allowance(window, Duration::from_secs(45)),
        Duration::from_secs(135)
    );
    assert_eq!(
        open_paths_allowance(window, Duration::from_secs(150)),
        Duration::from_secs(60),
        "never less than a third"
    );
    assert_eq!(
        open_paths_allowance(Duration::from_secs(12), Duration::from_secs(45)),
        Duration::from_secs(4)
    );
}

/// The bound runs when never recorded, over the bound, 30 minutes on,
/// or after the clock went back; otherwise it waits.
#[test]
fn the_archive_bound_is_due_every_thirty_minutes_unless_over() {
    let now = 10 * RETIRE_ARCHIVE_BOUND_INTERVAL_MS;
    let within = |observed_at_ms| crate::broker::archive_bound::LastArchiveBound {
        observed_at_ms,
        over_bound: false,
        partial: false,
        total_known: true,
        only_pool_absent: false,
        eviction_unfinished: false,
    };
    assert!(archive_bound_due(None, now));
    assert!(!archive_bound_due(Some(within(now - 60_000)), now));
    assert!(archive_bound_due(
        Some(crate::broker::archive_bound::LastArchiveBound {
            over_bound: true,
            ..within(now - 60_000)
        }),
        now
    ));
    assert!(archive_bound_due(
        Some(within(now - RETIRE_ARCHIVE_BOUND_INTERVAL_MS)),
        now
    ));
    assert!(archive_bound_due(Some(within(now + 60_000)), now));
}

/// A last pass that did not measure every archive may undercount: the
/// next run measures again rather than trusting it for 30 minutes.
#[test]
fn a_partial_archive_bound_record_is_due_again() {
    let now = 10 * RETIRE_ARCHIVE_BOUND_INTERVAL_MS;
    let partial = crate::broker::archive_bound::LastArchiveBound {
        observed_at_ms: now - 60_000,
        over_bound: false,
        partial: true,
        total_known: false,
        only_pool_absent: false,
        eviction_unfinished: false,
    };
    assert!(archive_bound_due(Some(partial), now));
    assert!(!archive_bound_due(
        Some(crate::broker::archive_bound::LastArchiveBound {
            partial: false,
            total_known: true,
            ..partial
        }),
        now
    ));
}

/// A partial pass whose total is known from earlier sizes waits the
/// normal interval, unless over the bound or the clock went back.
#[test]
fn a_partial_archive_bound_record_with_a_known_total_waits() {
    let now = 10 * RETIRE_ARCHIVE_BOUND_INTERVAL_MS;
    let known = crate::broker::archive_bound::LastArchiveBound {
        observed_at_ms: now - 60_000,
        over_bound: false,
        partial: true,
        total_known: true,
        only_pool_absent: false,
        eviction_unfinished: false,
    };
    assert!(!archive_bound_due(Some(known), now));
    // Not known for an absent pool alone waits too; over the bound and
    // at the interval it does not.
    let absent = crate::broker::archive_bound::LastArchiveBound {
        total_known: false,
        only_pool_absent: true,
        ..known
    };
    assert!(!archive_bound_due(Some(absent), now));
    for due in [
        crate::broker::archive_bound::LastArchiveBound {
            over_bound: true,
            ..absent
        },
        crate::broker::archive_bound::LastArchiveBound {
            observed_at_ms: now - RETIRE_ARCHIVE_BOUND_INTERVAL_MS,
            ..absent
        },
        crate::broker::archive_bound::LastArchiveBound {
            only_pool_absent: false,
            ..absent
        },
    ] {
        assert!(archive_bound_due(Some(due), now), "{due:?}");
    }
    for due in [
        crate::broker::archive_bound::LastArchiveBound {
            over_bound: true,
            ..known
        },
        crate::broker::archive_bound::LastArchiveBound {
            eviction_unfinished: true,
            ..known
        },
        crate::broker::archive_bound::LastArchiveBound {
            observed_at_ms: now - RETIRE_ARCHIVE_BOUND_INTERVAL_MS,
            ..known
        },
        crate::broker::archive_bound::LastArchiveBound {
            observed_at_ms: now + 60_000,
            ..known
        },
    ] {
        assert!(archive_bound_due(Some(due), now), "{due:?}");
    }
}

/// A run whose open paths cannot be resolved in time says the closed
/// lap was not reached, instead of leaving `closed_stop` empty.
#[test]
fn unresolved_open_paths_report_the_closed_lap_not_reached() {
    let (_owner, _storage, mut broker) = fixture();
    let _open = broker.start_worktree("open unresolved", None).unwrap();
    let (_session, worktree) = closed(&mut broker, "not reached", |_| {});

    let report = broker.run_checkout_retirement(Instant::now()).unwrap();

    assert_eq!(report.closed_stop, "not_reached_open_paths", "{report:#?}");
    assert_eq!(report.closed_examined, 0, "{report:#?}");
    assert_eq!(report.open_path_resolutions, 0, "{report:#?}");
    assert!(worktree.exists(), "nothing judged without the open paths");
}

/// With 50 or more closed checkouts waiting, the closed lap runs before
/// the strip passes; below that the strip passes go first.
#[test]
fn a_large_closed_backlog_runs_the_closed_lap_first() {
    assert!(!closed_lap_first(49));
    assert!(closed_lap_first(50));
    let (_owner, _storage, mut broker) = fixture();
    let mut progress = CheckoutRetirementProgress::default();
    progress.strip.backlog.closed_folders = 60;
    broker
        .store_ref()
        .meta_set(
            CHECKOUT_RETIREMENT_PROGRESS_KEY,
            &serde_json::to_string(&progress).unwrap(),
        )
        .unwrap();
    let (session, worktree) = closed(&mut broker, "closed first", |_| {});
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };

    assert!(report.closed_lap_first, "{report:#?}");
    assert_eq!(report.closed_examined, 1, "{report:#?}");
    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(retired_away(&worktree));
    assert!(is_cleaned(&broker, session.id));
    assert_eq!(
        recorder
            .totals()
            .1
            .get("checkout_retirement_closed_lap_first")
            .copied(),
        Some(1)
    );
}

/// The strip pass goes on from where the last one stopped: a checkout
/// kept every pass (a process uses it) does not take the cap from the
/// ones after it.
#[test]
fn the_strip_pass_resumes_from_its_cursor() {
    let (_owner, _storage, mut broker) = fixture();
    let (_used, used_worktree) = closed_with_dependencies(&mut broker, "cursor used");
    let (_next, next_worktree) = closed_with_dependencies(&mut broker, "cursor next");
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
            pid: std::process::id(),
            command: "node".into(),
            descriptor: "cwd".into(),
            file_type: Some("DIR".into()),
            path: std::fs::canonicalize(&used_worktree).unwrap(),
        }]),
    ));
    let far = Instant::now() + Duration::from_secs(600);
    let pass = |broker: &crate::Broker| {
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        broker.strip_closed_checkouts(&mut run, far, 1)
    };

    let first = pass(&broker);
    let second = pass(&broker);

    assert_eq!(
        first.refused.get("process_using_checkout"),
        Some(&1),
        "{first:#?}"
    );
    assert_eq!(second.checkouts_stripped, 1, "{second:#?}");
    assert!(!next_worktree.join("node_modules").exists());
    assert!(used_worktree.join("node_modules").exists());
}

/// The retirement run sweeps stale reclaim-plan review snapshots from
/// the pool root, as the plan writer does, and keeps fresh ones.
#[test]
fn the_retirement_run_prunes_stale_reclaim_plan_snapshots() {
    let (_owner, _storage, mut broker) = fixture();
    // A first session creates and binds the worktree root.
    let (_session, _worktree) = closed(&mut broker, "binds the root", |_| {});
    let root = broker
        .require_bound_repository_worktree_root("test")
        .unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let snapshot = |fill: char, age_days: u64| {
        let path = root.join(format!(
            ".aethyme-reclaim-plan-{}.json",
            fill.to_string().repeat(64)
        ));
        std::fs::write(&path, "{}").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(age_days * 86_400))
            .unwrap();
        path
    };
    let old = snapshot('a', 8);
    let fresh = snapshot('b', 0);

    run(&mut broker);

    assert!(!old.exists());
    assert!(fresh.exists());
}
