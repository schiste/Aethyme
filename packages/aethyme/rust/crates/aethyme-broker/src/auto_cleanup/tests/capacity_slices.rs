//! Worker slices under capacity pressure.

use super::*;

/// The background worker's own removal slice frees a slot under capacity
/// pressure without any cleanup request, then backs off once only kept
/// checkouts remain instead of re-judging them every run.
#[test]
fn the_worker_capacity_slice_removes_and_then_backs_off() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, landed) = closed_landed_checkout(&mut broker, "worker frees a slot");
    let (_kept_session, kept) = closed_landed_checkout(&mut broker, "worker keeps notes");
    std::fs::write(kept.join("notes.txt"), "somebody's notes\n").unwrap();
    let root = broker.main_root().to_path_buf();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[worktrees]\nmax_checkouts = 1\n",
    )
    .unwrap();

    let first = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("two checkouts against a limit of one is pressure");
    assert_eq!(first.removed.len(), 1, "{first:#?}");
    assert!(!landed.exists());
    assert!(first.lanes.is_some_and(|lanes| lanes.capacity_pressure));
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.trigger, "pressure", "{slice:#?}");
    assert_eq!(
        slice.removal_cap, 12,
        "pressure keeps its limits: {slice:#?}"
    );

    let second = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("one kept checkout against a limit of one is still pressure");
    assert!(second.removed.is_empty(), "{second:#?}");
    assert!(kept.join("notes.txt").is_file());
    assert!(
        broker
            .run_capacity_removal_slice(Instant::now())
            .unwrap()
            .is_none(),
        "a slice that removed nothing backs off"
    );
    assert!(!broker.capacity_removal_due(now_ms()).unwrap());
}

/// A slice stops at its removal allowance, one removal at a time, so a
/// long backlog cannot turn into a burst of forced removals, and says
/// so in its record.
#[test]
fn a_worker_capacity_slice_caps_its_removals() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..5)
        .map(|index| closed_landed_checkout(&mut broker, &format!("backlog {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    let report = broker
        .run_capacity_removal_slice_with(Instant::now(), slice_allowing(4))
        .unwrap()
        .expect("five checkouts against a limit of one is pressure");
    assert_eq!(report.removed.len(), 4, "{report:#?}");
    assert_eq!(worktrees.iter().filter(|path| path.exists()).count(), 1);
    let slice = broker
        .last_capacity_removal_slice()
        .expect("a slice records itself");
    assert_eq!(slice.stop_reason.as_deref(), Some("cap"), "{slice:#?}");
    assert_eq!(slice.removal_cap, 4, "{slice:#?}");
    assert_eq!(slice.passes, 4, "one removal per pass: {slice:#?}");
    assert_eq!(
        slice.retry_in_ms, None,
        "a slice that removed runs again at once"
    );
    assert!(
        slice.lock_held_ms > 0 && slice.lock_wait_ms == 0,
        "{slice:#?}"
    );
    assert!(
        slice.lock_yield_ms >= 3 * 400,
        "without a pacer, the lock is still left free between passes: {slice:#?}"
    );
}

/// The worker's own allowance lets one slice clear a backlog the old
/// cap of four left for later runs.
#[test]
fn the_worker_slice_removes_more_than_four_while_the_backlog_lasts() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let worktrees = (0..6)
        .map(|index| closed_landed_checkout(&mut broker, &format!("long backlog {index}")).1)
        .collect::<Vec<_>>();
    limit_checkouts_to_one(&broker);
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("six checkouts against a limit of one is pressure");
    assert_eq!(report.removed.len(), 6, "{report:#?}");
    assert!(worktrees.iter().all(|path| !path.exists()));
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("nothing_selected"),
        "{slice:#?}"
    );
}

/// A checkout judged and kept costs none of the removal allowance: a
/// slice allowed two removals removes two even when it kept one first.
#[test]
fn a_kept_checkout_does_not_consume_the_removal_allowance() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_first, first) = closed_landed_checkout(&mut broker, "allowance first");
    let (_second, second) = closed_landed_checkout(&mut broker, "allowance second");
    let (kept_session, kept) = closed_landed_checkout(&mut broker, "allowance keeps notes");
    std::fs::write(kept.join("notes.txt"), "somebody's notes\n").unwrap();
    // Judged first: a merged pull request puts it ahead of the others.
    record_merged_pull_request(&mut broker, kept_session.id, 91);
    limit_checkouts_to_one(&broker);
    let report = broker
        .run_capacity_removal_slice_with(Instant::now(), slice_allowing(2))
        .unwrap()
        .expect("three checkouts against a limit of one is pressure");
    assert_eq!(report.removed.len(), 2, "{report:#?}");
    assert!(!first.exists() && !second.exists());
    assert!(kept.join("notes.txt").is_file());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert!(slice.kept >= 1, "the kept checkout was judged: {slice:#?}");
    assert_eq!(slice.stop_reason.as_deref(), Some("cap"), "{slice:#?}");
}

/// A foreground command waiting for the GC lock (`start` at the limit)
/// is yielded to before the slice takes the lock: nothing is removed,
/// the slice says why, and it comes back after the short lock back-off.
#[test]
fn a_worker_capacity_slice_yields_to_a_waiting_foreground_command() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, landed) = closed_landed_checkout(&mut broker, "yield to start");
    limit_checkouts_to_one(&broker);
    let root = broker.main_root().to_path_buf();
    let mut waiter = Command::new("sleep").arg("60").spawn().unwrap();
    let waiters = root.join(".aethyme/run/gc-lock-waiters");
    std::fs::create_dir_all(&waiters).unwrap();
    std::fs::write(waiters.join(waiter.id().to_string()), b"").unwrap();

    let report = broker.run_capacity_removal_slice(Instant::now());
    let _ = waiter.kill();
    let _ = waiter.wait();
    assert!(report.unwrap().is_none(), "no removal pass ran");
    assert!(
        landed.exists(),
        "the waiting command removes it, not the worker"
    );
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("yielded_to_foreground"),
        "{slice:#?}"
    );
    assert_eq!(slice.outcome, "lock_busy", "{slice:#?}");
    assert_eq!(slice.passes, 0, "{slice:#?}");
    assert_eq!(slice.retry_in_ms, Some(60_000), "{slice:#?}");
    assert!(!broker.capacity_removal_due(now_ms()).unwrap());
}

/// Passes whose selected checkout is kept at the last step are bounded:
/// the slice stops after four of them, holds the lock at most about half
/// the time, never judges the same checkout twice, and waits a minute.
#[test]
fn kept_only_passes_are_bounded_and_never_repeat_a_checkout() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let mut blocked = Vec::new();
    for index in 0..5 {
        let (session, worktree) =
            closed_landed_checkout(&mut broker, &format!("kept at apply {index}"));
        record_merged_pull_request(&mut broker, session.id, 200 + index);
        let admission = crate::file_lock::artifact_use::begin_artifact_use(
            broker.main_root(),
            &worktree,
            session.id,
            "apply-only blocker",
        )
        .unwrap();
        let crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) = admission
        else {
            panic!("artifact-use protocol should be available for this test");
        };
        drop(producer);
        blocked.push(worktree);
    }
    limit_checkouts_to_one(&broker);
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("pressure runs a slice");
    assert!(report.removed.is_empty(), "{report:#?}");
    assert!(blocked.iter().all(|path| path.exists()));
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(
        slice.stop_reason.as_deref(),
        Some("kept_only_limit"),
        "{slice:#?}"
    );
    assert_eq!(slice.passes, 4, "{slice:#?}");
    assert_eq!(slice.kept_only_passes, 4, "{slice:#?}");
    let mut kept = report
        .kept
        .iter()
        .map(|kept| kept.worktree.clone())
        .collect::<Vec<_>>();
    let judged = kept.len();
    kept.sort();
    kept.dedup();
    assert_eq!(kept.len(), judged, "no checkout judged twice: {report:#?}");
    assert!(
        slice.retry_in_ms.is_some_and(|wait| wait >= 60_000),
        "{slice:#?}"
    );
}

/// A pass's selection and revalidation honor the pass budget, not the
/// slice's: with a pass budget too short to revalidate, nothing is
/// removed although the slice itself has time.
#[test]
fn a_capacity_pass_is_bounded_by_the_pass_budget() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, landed) = closed_landed_checkout(&mut broker, "pass budget");
    limit_checkouts_to_one(&broker);
    let limits = crate::gc::CapacitySliceLimits {
        pass_budget: Duration::from_millis(1),
        ..crate::gc::CapacitySliceLimits::WORKER
    };
    let report = broker
        .run_capacity_removal_slice_with(Instant::now(), limits)
        .unwrap();
    assert!(
        report.is_none_or(|report| report.removed.is_empty()),
        "nothing is removed inside a 1 ms pass"
    );
    assert!(landed.exists());
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.pass_budget_ms, 1, "{slice:#?}");
}

/// `broker start` at the checkout limit, waiting for a held GC lock,
/// announces itself so the worker yields, and runs its pass once the
/// lock is free.
#[test]
fn start_announces_itself_while_it_waits_for_the_gc_lock() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, landed) = closed_landed_checkout(&mut broker, "start waits");
    limit_checkouts_to_one(&broker);
    let root = broker.main_root().to_path_buf();
    let held = crate::gc::GcLock::acquire(&root).unwrap();
    let notice = root
        .join(".aethyme/run/gc-lock-waiters")
        .join(std::process::id().to_string());
    let holder = std::thread::spawn(move || {
        let mut announced = false;
        for _ in 0..100 {
            if notice.is_file() {
                announced = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(held);
        announced
    });
    let report = broker
        .auto_cleanup_for_checkout_capacity(
            Duration::from_secs(20),
            Duration::from_secs(20),
            None,
            false,
            RemovalSelection::Probe,
        )
        .unwrap();
    assert!(holder.join().unwrap(), "the waiter announced itself");
    let report = report.expect("the lock was released within the wait");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!landed.exists());
}

/// A slice that finds the GC lock held backs off briefly instead of
/// letting every broker open respawn the worker into the same lock.
#[test]
fn a_worker_capacity_slice_backs_off_when_the_gc_lock_is_held() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, landed) = closed_landed_checkout(&mut broker, "lock held");
    let root = broker.main_root().to_path_buf();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[worktrees]\nmax_checkouts = 1\n",
    )
    .unwrap();
    let held = crate::gc::GcLock::acquire(&root).unwrap();
    assert!(
        broker
            .run_capacity_removal_slice(Instant::now())
            .unwrap()
            .is_none()
    );
    assert!(!broker.capacity_removal_due(now_ms()).unwrap());
    drop(held);
    assert!(landed.exists());
    let slice = broker
        .last_capacity_removal_slice()
        .expect("a slice records itself");
    assert_eq!(slice.outcome, "lock_busy", "{slice:#?}");
    assert_eq!(slice.passes, 0, "{slice:#?}");
}

/// A slice whose checkout path index is mid-lap, with more of the lap
/// left than one refresh call advances, finishes the lap and then judges
/// checkouts. It used to find no inventory, examine nothing and back off
/// for ten minutes; on a repository with thousands of registered
/// sessions that happened whenever another lane had rewound the lap.
#[test]
fn a_capacity_slice_finishes_a_long_cohort_index_lap_before_selecting() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, landed) = closed_landed_checkout(&mut broker, "long lap frees a slot");
    let (_kept_session, kept) = closed_landed_checkout(&mut broker, "long lap keeps notes");
    std::fs::write(kept.join("notes.txt"), "somebody's notes\n").unwrap();
    let root = broker.main_root().to_path_buf();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[worktrees]\nmax_checkouts = 1\n",
    )
    .unwrap();
    let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
    let mut complete = false;
    for _ in 0..16 {
        complete = broker
            .refresh_cleanup_cohort_aliases(None)
            .unwrap()
            .is_some_and(|state| state.complete);
        if complete {
            break;
        }
    }
    assert!(complete, "the fixture's path index completes");
    // Another lane asks for fresh filesystem coverage: the completed lap
    // is rewound to its start.
    let rewound = broker
        .store()
        .begin_cleanup_cohort_alias_refresh(namespace, now_ms())
        .unwrap();
    assert!(!rewound.complete);
    assert_eq!(rewound.after_session_id, 0);

    // One session per page and one page per refresh call: the lap is
    // longer than any single call, as thousands of sessions are.
    COHORT_SCAN_LIMITS.with(|limits| limits.set(Some((1, 1))));
    let report = broker.run_capacity_removal_slice(Instant::now());
    COHORT_SCAN_LIMITS.with(|limits| limits.set(None));
    let report = report.unwrap().expect("pressure runs a slice");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!landed.exists());
    assert!(kept.join("notes.txt").is_file());
    let slice = broker
        .last_capacity_removal_slice()
        .expect("a slice records itself");
    assert_eq!(slice.outcome, "removed", "{slice:#?}");
    assert!(slice.index_complete, "{slice:#?}");
}

/// The slice's own result survives a later pass's report: `gc plan` and
/// `status` show why it removed nothing, counted per keep code, with the
/// ignored directory that holds a checkout and the line that would
/// release it. Nothing kept is removed.
#[test]
fn a_capacity_slice_that_removes_nothing_says_why_in_its_own_record() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    std::fs::write(root.join(".git/info/exclude"), "project-cache/\n").unwrap();
    let (_cached_session, cached) = closed_landed_checkout(&mut broker, "slice keeps a cache");
    touch(&cached, "project-cache/quality/index.json");
    let (_noted_session, noted) = closed_landed_checkout(&mut broker, "slice keeps notes");
    std::fs::write(noted.join("notes.txt"), "somebody's notes\n").unwrap();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[worktrees]\nmax_checkouts = 1\n",
    )
    .unwrap();

    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("pressure runs a slice");
    assert!(report.removed.is_empty(), "{report:#?}");
    assert!(cached.join("project-cache/quality/index.json").is_file());
    assert!(noted.join("notes.txt").is_file());
    let slice = broker
        .last_capacity_removal_slice()
        .expect("a slice records itself");
    assert_eq!(slice.outcome, "nothing_removable", "{slice:#?}");
    assert_eq!(slice.removed, 0);
    assert!(slice.examined >= 2, "{slice:#?}");
    assert_eq!(
        slice.kept_by_code.get("ignored_content"),
        Some(&1),
        "{slice:#?}"
    );
    assert_eq!(
        slice.kept_by_code.get("uncommitted_changes"),
        Some(&1),
        "{slice:#?}"
    );
    assert_eq!(
        slice.blocked_by_ignored,
        vec![BlockedByIgnored {
            name: "project-cache/".into(),
            checkouts: 1,
            config_line: Some("[cleanup] regenerable = [\"project-cache\"]".into()),
            config_refusal: None,
        }]
    );
    assert!(slice.index_complete, "{slice:#?}");
    assert_eq!(slice.lap_remaining, 0, "{slice:#?}");
    assert!(
        slice
            .retry_after_ms
            .is_some_and(|at| at > now_ms() + 5 * 60_000),
        "a finished lap with nothing removable backs off fully: {slice:#?}"
    );

    // A broker open's pass writes the shared report; the slice record
    // is not part of it and is still shown alongside it.
    broker
        .record_auto_cleanup_report(&AutoCleanupReport {
            enabled: true,
            deferred: 2,
            ..AutoCleanupReport::default()
        })
        .unwrap();
    let stored = broker
        .store()
        .meta_get(AUTO_CLEANUP_LAST_REPORT_KEY)
        .unwrap()
        .unwrap();
    assert!(!stored.contains("capacity_removal"), "{stored}");
    let shown = broker.last_auto_cleanup_report().unwrap();
    assert_eq!(shown.capacity_removal.as_ref(), Some(&slice));
    let status = broker.status(now_ms()).unwrap();
    assert_eq!(status.capacity_removal.as_ref(), Some(&slice));
}
