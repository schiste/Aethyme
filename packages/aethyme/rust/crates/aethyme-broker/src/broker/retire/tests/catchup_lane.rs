//! The lane that empties the trash: laps, waits and hand-overs.

use super::*;

/// Retire a closed checkout into the trash and age its entry past a
/// day, so the trash is behind; returns the entry's path.
fn trashed_day_old_entry(broker: &mut crate::Broker, label: &str) -> PathBuf {
    let (session, worktree) = closed(broker, label, |_| {});
    let current = broker.store_ref().session(session.id).unwrap();
    {
        let _lane = RetirementLaneScope::enter();
        broker
            .remove_checkout_through_trash(&current, &worktree, true)
            .unwrap();
    }
    let (dir, name, row) = broker
        .checkout_trash_rows()
        .into_iter()
        .flat_map(|(dir, entries)| {
            entries
                .into_iter()
                .map(move |(name, row)| (dir.clone(), name, row))
        })
        .find(|(_, _, row)| row.session_id == session.id && !row.stripped)
        .unwrap();
    let old = format!("0000000000001-{}-1-1", session.id);
    std::fs::rename(dir.join(&name), dir.join(&old)).unwrap();
    broker
        .update_meta_json(
            CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
            |rows: &mut crate::checkout_trash::TrashRows| {
                if let Some(entries) = rows.get_mut(&dir) {
                    entries.remove(&name);
                    entries.insert(old.clone(), row);
                }
            },
        )
        .unwrap();
    dir.join(old)
}

fn no_pressure() -> crate::checkout_trash::HostPressure {
    crate::checkout_trash::HostPressure::default()
}

/// The continuing catch-up lane drains while the trash is behind and
/// ends once it is not; it stops at its cap and at critical memory
/// pressure without deleting, and only one lane runs per host.
#[test]
fn the_catchup_lane_drains_until_caught_up_within_its_bounds() {
    let (owner, _storage, mut broker) = fixture();
    let entry = trashed_day_old_entry(&mut broker, "catch up");
    let host = owner.path();
    assert!(
        broker
            .checkout_trash_deletable_backlog(&broker.checkout_trash_rows())
            .behind(crate::clock::epoch_ms())
    );

    let capped = broker.run_checkout_trash_catchup(Some(host), Duration::ZERO, no_pressure);
    assert_eq!(capped.end, TrashCatchupEnd::Cap, "{capped:?}");
    assert_eq!(capped.slices, 0);
    assert!(entry.exists());

    let pressured =
        broker.run_checkout_trash_catchup(Some(host), Duration::from_secs(60), critical_memory);
    assert_eq!(pressured.end, TrashCatchupEnd::Pressure, "{pressured:?}");
    assert!(entry.exists());

    let lane = crate::checkout_trash::try_deleter_lock(&host.join(TRASH_CATCHUP_LOCK_FILE))
        .unwrap()
        .unwrap();
    let busy = broker.run_checkout_trash_catchup(Some(host), Duration::from_secs(60), no_pressure);
    assert_eq!(busy.end, TrashCatchupEnd::LaneBusy, "{busy:?}");
    drop(lane);
    let unavailable = broker.run_checkout_trash_catchup(None, Duration::from_secs(60), no_pressure);
    assert_eq!(unavailable.end, TrashCatchupEnd::LaneBusy);
    assert!(entry.exists());

    let caught_up =
        broker.run_checkout_trash_catchup(Some(host), Duration::from_secs(60), no_pressure);
    assert_eq!(caught_up.end, TrashCatchupEnd::CaughtUp, "{caught_up:?}");
    assert!(caught_up.slices >= 1, "{caught_up:?}");
    assert!(caught_up.entries_removed >= 1, "{caught_up:?}");
    assert!(!entry.exists());
    assert!(caught_up.elapsed < Duration::from_secs(60));
}

/// The lane process's body drains this repository's trash until no
/// entry is deletable (the worker starts it whenever the trash holds
/// entries), ends caught up, and reports a start delay measured from the
/// worker's start; with this repository's own lane already live it ends
/// at once, removing nothing.
#[test]
fn the_catchup_lane_process_drains_until_empty_from_the_workers_start() {
    let (owner, _storage, mut broker) = fixture();
    let entry = trashed_day_old_entry(&mut broker, "process");
    let host = owner.path();
    let lane_path = host.join(TRASH_CATCHUP_LOCK_FILE);
    // Another live process's lane of this repository (pid 1 stands in
    // for it) holds the host lane.
    let own = crate::checkout_trash::try_deleter_lock(&lane_path)
        .unwrap()
        .unwrap();
    std::fs::write(
        &lane_path,
        format!(
            "pid 1 since 0\nrepository {}\n",
            broker.main_root().display()
        ),
    )
    .unwrap();
    let busy = broker.run_checkout_trash_catchup_process(
        Some(host),
        Some(crate::clock::epoch_ms()),
        "important",
        no_pressure,
    );
    assert_eq!(busy.len(), 1, "own lane live: no retry ({busy:?})");
    assert_eq!(busy[0].end, TrashCatchupEnd::LaneBusy);
    assert!(busy[0].lane_held_by_own_repository);
    assert!(entry.exists());
    drop(own);
    std::fs::write(&lane_path, "").unwrap();

    let worker_started_ms = crate::clock::epoch_ms() - 5_000;
    let laps = broker.run_checkout_trash_catchup_process(
        Some(host),
        Some(worker_started_ms),
        "important",
        no_pressure,
    );
    assert_eq!(laps.len(), 1, "{laps:?}");
    assert_eq!(laps[0].end, TrashCatchupEnd::CaughtUp);
    assert!(laps[0].first_slice_at.is_some());
    assert!(!entry.exists());
    assert!(TrashCatchupBounds::worker().until_empty);
}

/// The worker's spawn decision: a lane process is wanted for a
/// deletable entry, not for unconfirmed rows alone, and never while a
/// lane process of this repository is alive (one waiter per
/// repository); a second process for the repository ends at once.
#[test]
fn one_lane_process_per_repository_and_only_for_deletable_entries() {
    let (owner, _storage, mut broker) = fixture();
    let host = owner.path();
    assert!(
        !broker.checkout_trash_catchup_needed(Some(host)),
        "empty trash"
    );

    let (session, worktree) = closed(&mut broker, "pending only", |_| {});
    let pool = worktree.parent().unwrap().to_path_buf();
    let common = broker.main_git_common_dir().unwrap();
    let repo = crate::git::GitRepo::discover(broker.main_root()).unwrap();
    let mut pending = None;
    let trashed = crate::checkout_trash::move_worktree_to_trash(
        &repo,
        &common,
        &pool,
        &worktree,
        session.id,
        &mut |_, _, row| {
            pending = Some(row);
            Ok(())
        },
    )
    .unwrap();
    broker
        .record_checkout_trash_row(&trashed.trash_dir, &trashed.entry, pending.unwrap())
        .unwrap();
    assert!(
        !broker.checkout_trash_catchup_needed(Some(host)),
        "an unconfirmed row alone costs no process"
    );

    let entry = trashed_day_old_entry(&mut broker, "deletable");
    assert!(broker.checkout_trash_catchup_needed(Some(host)));
    let waiter = crate::checkout_trash::try_catchup_lane_lock(
        &broker.checkout_trash_repository_lane_lock_path(host),
        broker.main_root(),
    )
    .unwrap()
    .unwrap();
    assert!(broker.checkout_trash_lane_process_present(host));
    assert!(
        !broker.checkout_trash_catchup_needed(Some(host)),
        "a lane process of this repository is alive"
    );
    let second =
        broker.run_checkout_trash_catchup_process(Some(host), None, "important", no_pressure);
    assert!(second.is_empty(), "{second:?}");
    assert!(entry.exists());
    drop(waiter);
    assert!(!broker.checkout_trash_lane_process_present(host));
    assert!(broker.checkout_trash_catchup_needed(Some(host)));
}

/// Reproduces 0.8.134 on the busiest repository: the host lane lock
/// held by something that is not a lane (a probe of an older release,
/// whose holder line is `pid <n> since <ms>` with no repository) while
/// a lane starts. The lane must not end `lane_busy`: it waits, retries,
/// and drains once the lock is free.
#[test]
fn a_lane_waits_out_a_holder_that_names_no_repository_and_then_drains() {
    let (owner, _storage, mut broker) = fixture();
    let entry = trashed_day_old_entry(&mut broker, "probe holder");
    let host = owner.path();
    let lane_path = host.join(TRASH_CATCHUP_LOCK_FILE);
    let probe = crate::checkout_trash::try_deleter_lock(&lane_path)
        .unwrap()
        .unwrap();
    let holder = crate::checkout_trash::catchup_lane_holder(&lane_path).unwrap();
    assert_eq!(holder.repository, None, "{holder:?}");
    assert_eq!(
        broker.checkout_trash_catchup_lane_state(host),
        CatchupLaneState::OtherRepository
    );
    // The lane notes that it waits after its first refused lap: only then is
    // the lock let go.
    let waits = host.join(TRASH_CATCHUP_WAITER_FILE);
    let release = std::thread::spawn(move || {
        let give_up = Instant::now() + Duration::from_secs(20);
        while !waits.exists() && Instant::now() < give_up {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(probe);
    });

    let laps = broker.run_checkout_trash_catchup_laps(
        Some(host),
        TrashCatchupBounds {
            total: Duration::from_secs(30),
            lap_max: Duration::from_secs(20),
            max_laps: 3,
            until_empty: true,
            lane_retry: Some(Duration::from_millis(300)),
        },
        no_pressure,
    );
    release.join().unwrap();

    assert!(laps.len() >= 2, "it waited and retried: {laps:?}");
    assert_eq!(laps[0].end, TrashCatchupEnd::LaneBusy);
    assert!(!laps[0].lane_held_by_own_repository);
    let last = laps.last().unwrap();
    assert_eq!(last.end, TrashCatchupEnd::CaughtUp, "{laps:?}");
    assert!(last.entries_removed >= 1, "{laps:?}");
    assert!(!entry.exists());
    // A lane empties its holder line when it lets go, so a lock-free
    // reader sees the lane gone.
    assert_eq!(
        crate::checkout_trash::catchup_lane_holder(&lane_path),
        None,
        "the lane cleared its line"
    );
    assert_eq!(
        broker.checkout_trash_catchup_lane_state(host),
        CatchupLaneState::Free
    );
}

/// A lane killed without running its drop (SIGKILL, a crash, a reboot)
/// leaves `pid X ... repository A` in the host lane file and in A's
/// lane-process file. With the locks free, a live unrelated process
/// that now has pid X must not stop A's deletion: the probes read a free
/// lock as no lane, so the retirement drain runs, a lane is wanted, and
/// the lane drains.
#[test]
fn a_stale_own_line_with_a_live_unrelated_pid_does_not_stop_deletion() {
    let (owner, _storage, mut broker) = fixture();
    let host = owner.path();
    let stale = format!(
        "pid 1 since 0\nrepository {}\n",
        broker.main_root().display()
    );
    let lane_path = host.join(TRASH_CATCHUP_LOCK_FILE);
    let process_path = broker.checkout_trash_repository_lane_lock_path(host);
    std::fs::write(&lane_path, &stale).unwrap();
    std::fs::write(&process_path, &stale).unwrap();
    assert!(
        crate::checkout_trash::catchup_lane_holder(&lane_path)
            .unwrap()
            .alive()
    );

    assert_eq!(
        broker.checkout_trash_catchup_lane_state(host),
        CatchupLaneState::Free
    );
    assert!(!broker.checkout_trash_lane_process_present(host));
    let drained_by_retirement = trashed_day_old_entry(&mut broker, "retired");
    let drained =
        broker.retirement_trash_drain(Some(host), Instant::now() + Duration::from_secs(600));
    assert!(!drained.skipped_for_catchup_lane, "{drained:?}");
    assert!(!drained_by_retirement.exists());

    std::fs::write(&lane_path, &stale).unwrap();
    let entry = trashed_day_old_entry(&mut broker, "lane");
    assert!(
        broker.checkout_trash_catchup_needed(Some(host)),
        "a lane is wanted"
    );
    let laps = broker.run_checkout_trash_catchup_process(
        Some(host),
        Some(crate::clock::epoch_ms()),
        "important",
        no_pressure,
    );
    assert_eq!(laps.len(), 1, "{laps:?}");
    assert_eq!(laps[0].end, TrashCatchupEnd::CaughtUp);
    assert!(!entry.exists());
}

/// Laps follow one another only after a lap that hit its cap, and never
/// more than the bound.
#[test]
fn back_to_back_catchup_laps_are_bounded() {
    let (owner, _storage, mut broker) = fixture();
    let entry = trashed_day_old_entry(&mut broker, "laps");
    let capped = |max_laps| TrashCatchupBounds {
        total: Duration::from_secs(60),
        lap_max: Duration::ZERO,
        max_laps,
        until_empty: false,
        lane_retry: None,
    };
    let laps = broker.run_checkout_trash_catchup_laps(Some(owner.path()), capped(3), no_pressure);
    assert_eq!(laps.len(), 3, "{laps:?}");
    assert!(laps.iter().all(|lap| lap.end == TrashCatchupEnd::Cap));
    let one = broker.run_checkout_trash_catchup_laps(Some(owner.path()), capped(1), no_pressure);
    assert_eq!(one.len(), 1);
    let no_time = broker.run_checkout_trash_catchup_laps(
        Some(owner.path()),
        TrashCatchupBounds {
            total: Duration::ZERO,
            ..capped(3)
        },
        no_pressure,
    );
    assert_eq!(no_time.len(), 1, "the total bounds the laps too");
    assert!(entry.exists());
    // A lap that is not capped (caught up) ends the run.
    let drained = broker.run_checkout_trash_catchup_laps(
        Some(owner.path()),
        TrashCatchupBounds {
            lap_max: Duration::from_secs(60),
            ..capped(3)
        },
        no_pressure,
    );
    assert_eq!(drained.len(), 1, "{drained:?}");
    assert_eq!(drained[0].end, TrashCatchupEnd::CaughtUp);
    assert!(!entry.exists());
    assert_eq!(
        TrashCatchupBounds::worker().max_laps,
        TRASH_CATCHUP_MAX_LAPS
    );
}

/// While this repository's catch-up lane is live, the retirement run
/// skips its own drain (counted, the trash left to the lane) instead of
/// waiting for the deleter lock. Another repository's live lane does not
/// serve this trash: the drain runs as before.
#[test]
fn the_retirement_drain_is_skipped_only_for_this_repositorys_lane() {
    let (owner, _storage, mut broker) = fixture();
    let other = trashed_day_old_entry(&mut broker, "other lane");
    let host = owner.path();
    let lane_path = host.join(TRASH_CATCHUP_LOCK_FILE);
    let foreign_root = owner.path().join("another-repository");

    let foreign = crate::checkout_trash::try_catchup_lane_lock(&lane_path, &foreign_root)
        .unwrap()
        .unwrap();
    assert_eq!(
        broker.checkout_trash_catchup_lane_state(host),
        CatchupLaneState::OtherRepository
    );
    let drained =
        broker.retirement_trash_drain(Some(host), Instant::now() + Duration::from_secs(600));
    assert!(!drained.skipped_for_catchup_lane, "{drained:?}");
    assert!(
        !other.exists(),
        "drained although another repository's lane is live"
    );
    drop(foreign);

    let entry = trashed_day_old_entry(&mut broker, "own lane");
    let own = crate::checkout_trash::try_catchup_lane_lock(&lane_path, broker.main_root())
        .unwrap()
        .unwrap();
    assert_eq!(
        broker.checkout_trash_catchup_lane_state(host),
        CatchupLaneState::ThisRepository
    );
    let started = Instant::now();
    let skipped =
        broker.retirement_trash_drain(Some(host), Instant::now() + Duration::from_secs(600));
    assert!(skipped.skipped_for_catchup_lane, "{skipped:?}");
    assert_eq!(skipped.end_reason(), "skipped_for_catchup_lane");
    assert_eq!(skipped.entries_removed, 0);
    assert!(skipped.entries_pending >= 1);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "no wait for the deleter lock"
    );
    assert!(entry.exists());
    drop(own);
    assert_eq!(
        broker.checkout_trash_catchup_lane_state(host),
        CatchupLaneState::Free
    );
    let drained =
        broker.retirement_trash_drain(Some(host), Instant::now() + Duration::from_secs(600));
    assert!(!drained.skipped_for_catchup_lane, "{drained:?}");
    assert!(!entry.exists());
}

/// A worker's lane that finds another repository's lane live notes that
/// it waits and retries within its time bound instead of giving up; a
/// holder that sees another repository waiting hands the lane over
/// between laps instead of chaining the next one.
#[test]
fn a_lane_waits_for_another_repositorys_lane_and_the_holder_hands_over() {
    let (owner, _storage, mut broker) = fixture();
    let entry = trashed_day_old_entry(&mut broker, "waiting");
    let host = owner.path();
    let lane_path = host.join(TRASH_CATCHUP_LOCK_FILE);
    let waiter_path = host.join(TRASH_CATCHUP_WAITER_FILE);
    let foreign_root = owner.path().join("another-repository");

    let foreign = crate::checkout_trash::try_catchup_lane_lock(&lane_path, &foreign_root)
        .unwrap()
        .unwrap();
    let waited = broker.run_checkout_trash_catchup_laps(
        Some(host),
        TrashCatchupBounds {
            total: Duration::from_millis(2_500),
            lap_max: Duration::from_secs(60),
            max_laps: 3,
            until_empty: false,
            lane_retry: Some(Duration::from_millis(200)),
        },
        no_pressure,
    );
    assert!(waited.len() >= 2, "retried: {waited:?}");
    assert!(
        waited.iter().all(|lap| {
            lap.end == TrashCatchupEnd::LaneBusy && !lap.lane_held_by_own_repository
        })
    );
    let note = std::fs::read_to_string(&waiter_path).unwrap();
    assert!(
        note.contains(&broker.main_root().display().to_string()),
        "{note}"
    );
    assert!(entry.exists());
    drop(foreign);

    // Its own lane clears its note; another repository's note makes a
    // capped lap the last one.
    let done = broker.run_checkout_trash_catchup_laps(
        Some(host),
        TrashCatchupBounds {
            total: Duration::from_secs(60),
            lap_max: Duration::ZERO,
            max_laps: 3,
            until_empty: false,
            lane_retry: None,
        },
        no_pressure,
    );
    assert_eq!(done.len(), 3, "{done:?}");
    assert!(!waiter_path.exists(), "the lane cleared its own note");
    std::fs::write(
        &waiter_path,
        format!("repository {}\n", foreign_root.display()),
    )
    .unwrap();
    let handed_over = broker.run_checkout_trash_catchup_laps(
        Some(host),
        TrashCatchupBounds {
            total: Duration::from_secs(60),
            lap_max: Duration::ZERO,
            max_laps: 3,
            until_empty: false,
            lane_retry: None,
        },
        no_pressure,
    );
    assert_eq!(handed_over.len(), 1, "{handed_over:?}");
    assert_eq!(handed_over[0].end, TrashCatchupEnd::Cap);
}

/// A catch-up slice stops at once, resumably, at a reading of critical
/// memory pressure, instead of going on at the floor; the entry stays
/// recorded and is not counted as failing.
#[test]
fn a_catchup_slice_yields_at_once_to_critical_memory_pressure() {
    let (owner, _storage, mut broker) = fixture();
    let entry = trashed_day_old_entry(&mut broker, "yield");
    let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
    let drained = broker.drain_checkout_trash_with(
        Some(&lock),
        Instant::now() + Duration::from_secs(60),
        DrainOptions {
            lock_wait: Duration::ZERO,
            yield_on_memory_critical: true,
            sample: critical_memory,
            threads: 1,
        },
    );
    assert!(drained.yielded_to_pressure, "{drained:?}");
    assert_eq!(drained.end_reason(), "pressure");
    assert!(drained.failed.is_empty(), "{drained:?}");
    assert!(entry.exists());
    let rows = broker.checkout_trash_rows();
    let name = entry.file_name().unwrap().to_string_lossy().into_owned();
    let row = rows
        .values()
        .find_map(|entries| entries.get(&name))
        .unwrap();
    assert_eq!(row.failures, 0);
}

/// A held deleter lock lengthens the wait between slice attempts, to a
/// ceiling, and a 120 s busy episode costs a handful of attempts.
#[test]
fn the_catchup_lane_backs_off_while_the_deleter_lock_is_held() {
    let secs = |streak| trash_catchup_busy_gap(streak).as_secs();
    assert_eq!(
        [
            secs(1),
            secs(2),
            secs(3),
            secs(4),
            secs(5),
            secs(6),
            secs(60)
        ],
        [1, 2, 4, 8, 16, 16, 16]
    );
    let (mut waited, mut attempts) = (0u64, 0u32);
    while waited < TRASH_CATCHUP_BUSY_MAX.as_secs() {
        attempts += 1;
        waited += secs(attempts);
    }
    assert!(
        attempts <= 12,
        "{attempts} attempts in a busy episode, was 120"
    );
}
