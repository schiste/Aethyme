//! One worker and one deleter for the whole host.

use super::*;

#[test]
fn the_measurement_lock_lives_in_the_host_deleter_directory() {
    let host = tempfile::tempdir().unwrap();
    HOST_DELETER_DIRECTORY.with(|directory| {
        *directory.borrow_mut() = Some(host.path().to_path_buf());
    });
    assert_eq!(
        measurement_host_lock_directory().as_deref(),
        Some(host.path())
    );
    // Without one the measurement lane skips its walk.
    HOST_DELETER_DIRECTORY.with(|directory| *directory.borrow_mut() = None);
    assert_eq!(measurement_host_lock_directory(), None);
}

/// Any number of repositories asking for a worker while one runs get
/// none: the lock is the host's, not the repository's.
#[test]
fn one_detached_worker_runs_for_the_whole_host() {
    let host = tempfile::tempdir().unwrap();
    HOST_DELETER_DIRECTORY.with(|directory| {
        *directory.borrow_mut() = Some(host.path().to_path_buf());
    });
    assert!(!host_artifact_worker_is_running_in(
        host_deleter_lock_directory()
    ));
    let HostWorkerSlot::Held(first) = try_host_artifact_worker_slot() else {
        panic!("the first worker takes the host slot");
    };
    for _ in 0..8 {
        assert!(host_artifact_worker_is_running_in(
            host_deleter_lock_directory()
        ));
        assert!(matches!(
            try_host_artifact_worker_slot(),
            HostWorkerSlot::Busy
        ));
    }
    drop(first);
    assert!(!host_artifact_worker_is_running_in(
        host_deleter_lock_directory()
    ));
    assert!(matches!(
        try_host_artifact_worker_slot(),
        HostWorkerSlot::Held(_)
    ));
    HOST_DELETER_DIRECTORY.with(|directory| *directory.borrow_mut() = None);
    assert!(matches!(
        try_host_artifact_worker_slot(),
        HostWorkerSlot::Unavailable
    ));
}

#[test]
fn host_deleter_lock_serialises_workers_across_repositories() {
    let host = tempfile::tempdir().unwrap();
    let poll = Duration::from_secs(2);
    let (first, waited) =
        wait_for_host_deleter_slot(Some(host.path()), Duration::ZERO, poll, |_| unreachable!());
    assert!(matches!(first, HostDeleterSlot::Held(_)));
    assert_eq!(waited, Duration::ZERO);

    // A second repository's worker polls with a fake sleep and gives up
    // after its wait, never deleting in parallel.
    let mut slept = Duration::ZERO;
    let (second, waited) =
        wait_for_host_deleter_slot(Some(host.path()), Duration::from_secs(5), poll, |step| {
            slept += step
        });
    assert!(matches!(second, HostDeleterSlot::Busy));
    assert_eq!(waited, Duration::from_secs(5));
    assert_eq!(slept, Duration::from_secs(5));

    // Released, the next worker takes it at once.
    drop(first);
    let (third, waited) =
        wait_for_host_deleter_slot(Some(host.path()), Duration::ZERO, poll, |_| unreachable!());
    assert!(matches!(third, HostDeleterSlot::Held(_)));
    assert_eq!(waited, Duration::ZERO);
    // Without a host state directory the worker proceeds unserialised.
    assert!(matches!(
        wait_for_host_deleter_slot(None, Duration::ZERO, poll, |_| unreachable!()).0,
        HostDeleterSlot::Unavailable
    ));
}

/// A pinned lane that cannot get the host deleter slot leaves its
/// request durable and runs nothing; the run records how long it waited
/// and how many deferred requests it served.
#[test]
fn a_lane_that_cannot_pin_the_host_deleter_slot_leaves_its_request_durable() {
    let root = tempfile::tempdir().unwrap();
    let host = tempfile::tempdir().unwrap();
    let (_storage, mut broker) = pacing_fixture_broker(root.path());
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "5")
        .unwrap();
    broker.record_coalesced_artifact_worker_request().unwrap();
    // Another repository's worker holds the machine's deleter slot.
    let (held, _) = wait_for_host_deleter_slot(
        Some(host.path()),
        Duration::ZERO,
        Duration::from_millis(1),
        |_| unreachable!(),
    );
    assert!(matches!(held, HostDeleterSlot::Held(_)));

    let clock = unattended_pacing::FakeClock::new();
    let scope = unattended_pacing::install(
        unattended_pacing::UnattendedPacer::new(
            unattended_pacing::UnlinkRate::Limited(1_000),
            Box::new(clock),
            Box::new(unattended_pacing::Scripted {
                samples: vec![unattended_pacing::PressureSample::default()],
                reads: Default::default(),
            }),
        )
        .with_host_directory(Some(host.path().to_path_buf())),
    );
    let coalesced = broker.take_coalesced_artifact_worker_requests().unwrap();
    unattended_pacing::record_requests_coalesced(coalesced);
    let mut ran = false;
    let lane = broker
        .with_host_deleter_pin(|_| {
            ran = true;
            Ok(())
        })
        .unwrap();
    assert!(lane.is_none() && !ran, "the loser must not delete");
    broker.persist_unattended_pacing_summary();
    drop(scope);

    assert!(broker.artifact_sweep_recovery_requested().unwrap());
    let pacing = broker
        .last_artifact_sweep_report()
        .unwrap()
        .map(|report| report.unattended_pacing);
    // No sweep report exists yet, so the summary is read directly.
    assert!(pacing.is_none());
    let namespace = broker.artifact_sweep_namespace().unwrap().to_string();
    let stored = broker
        .store()
        .meta_get(&scoped_artifact_sweep_key(
            &namespace,
            ARTIFACT_SWEEP_PACING_SUMMARY_KEY,
        ))
        .unwrap()
        .unwrap();
    let summary: UnattendedPacingSummary = serde_json::from_str(&stored).unwrap();
    // The pin's bounded wait, not a quarter of an hour.
    assert_eq!(summary.host_lock_wait_ms, 10_000);
    assert_eq!(summary.host_slot_busy, 1);
    assert_eq!(summary.host_slot_held_ms, 0);
    assert_eq!(summary.requests_coalesced, 1);
    assert_eq!(summary.entries_removed, 0);
    // The count was consumed by this run.
    assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 0);
}

#[test]
fn a_live_worker_skips_the_due_checks_and_counts_the_request_as_coalesced() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, mut broker) = pacing_fixture_broker(root.path());
    // No worker: the due checks run, nothing is counted, and the probe
    // left the lock free for the launch that may follow.
    assert!(
        !broker
            .worker_admission_coalesced_into_live_worker(root.path())
            .unwrap()
    );
    assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 0);
    let launch = try_artifact_sweep_worker_lock(root.path()).unwrap();
    assert!(launch.is_some(), "the probe kept the worker lock");
    // A worker holds its singleton: the due checks are skipped and the
    // request is counted once per open, as a coalesced request.
    for _ in 0..2 {
        assert!(
            broker
                .worker_admission_coalesced_into_live_worker(root.path())
                .unwrap()
        );
    }
    assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 2);
    drop(launch);
    assert!(
        !broker
            .worker_admission_coalesced_into_live_worker(root.path())
            .unwrap()
    );
}

/// A worker whose singleton another worker keeps through the handoff
/// wait gets no lock and says so, so it can exit successfully.
#[test]
fn a_second_worker_yields_to_the_active_one() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, _broker) = pacing_fixture_broker(root.path());
    let held = acquire_artifact_sweep_worker_lock(root.path()).unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    let lock =
        take_artifact_sweep_worker_lock_after_handoff(root.path(), 2, Duration::from_millis(1))
            .unwrap();
    drop(installed);
    assert!(lock.is_none());
    assert_eq!(
        recorder.totals().1.get("artifact_worker_already_active"),
        Some(&1)
    );
    drop(held);
    assert!(
        take_artifact_sweep_worker_lock_after_handoff(root.path(), 2, Duration::ZERO)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_live_repository_worker_blocks_a_second_one() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, _broker) = pacing_fixture_broker(root.path());
    let held = acquire_artifact_sweep_worker_lock(root.path()).unwrap();
    assert!(
        try_artifact_sweep_worker_lock(root.path())
            .unwrap()
            .is_none()
    );
    drop(held);
    assert!(
        try_artifact_sweep_worker_lock(root.path())
            .unwrap()
            .is_some()
    );
}

#[test]
fn continuation_hands_off_only_to_a_strictly_newer_installed_pair() {
    let running = (
        PathBuf::from("/m/v1/aethyme"),
        PathBuf::from("/m/v1/engine"),
    );
    let installed = (
        PathBuf::from("/m/v2/aethyme"),
        PathBuf::from("/m/v2/engine"),
    );
    let banner = |text: &'static str| move |_: &Path| Some(text.to_string());
    let pick = |running_version, probe: &dyn Fn(&Path) -> Option<String>| {
        newer_installed_pair(running.clone(), installed.clone(), running_version, probe)
    };
    assert_eq!(
        pick("0.8.189", &banner("aethyme 0.8.190 build_date=x")),
        installed
    );
    assert_eq!(pick("0.8.190", &banner("aethyme 0.8.190")), running);
    assert_eq!(pick("0.8.190", &banner("aethyme 0.8.189")), running);
    assert_eq!(pick("0.8.189", &|_: &Path| None), running);
    assert_eq!(pick("0.8.189", &banner("garbage")), running);
}

#[test]
fn test_harness_executable_is_never_selected_as_the_detached_runtime() {
    assert!(
        artifact_worker_binaries().is_none(),
        "Cargo test executables must never be launched as installed workers"
    );
}

#[cfg(unix)]
#[test]
fn artifact_worker_lock_refuses_hard_links_without_mutating_the_target() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let run = root.join(".aethyme/run");
    std::fs::create_dir_all(&run).unwrap();
    let protected = root.join("protected-data");
    std::fs::write(&protected, b"keep this file intact\n").unwrap();
    let lock_path = run.join("gc-artifact-worker.lock");
    std::fs::hard_link(&protected, &lock_path).unwrap();

    assert!(artifact_sweep_worker_lock_file(root).is_err());
    assert_eq!(
        std::fs::read(&protected).unwrap(),
        b"keep this file intact\n",
        "the worker must never truncate a hard-linked target"
    );
}
