//! Retiring abandoned sessions from the worker.

use super::*;

/// A worker refused the process listing (it inherited a sandboxed
/// caller's sandbox) closes nothing, an `Unbound` session included, and
/// stops its retirement lane with the request pending for a worker that
/// can see.
#[cfg(unix)]
#[test]
fn a_worker_refused_the_process_listing_closes_nothing_and_stops() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let stale = broker
        .start_worktree("retirement under a refused listing", None)
        .unwrap();
    age_open_session_for_retirement(&mut broker, stale.id, Path::new(&stale.worktree_path));
    let policy = load_retention_policy(root).unwrap();
    let request_generation = broker
        .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
        .unwrap()
        .expect("a retirement request is queued");

    crate::session_holder::deny_process_tables_for_test(true);
    let result = broker.run_session_retirement_recovery_worker_loop(
        request_generation,
        Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
        Some(Duration::from_secs(5)),
    );
    crate::session_holder::deny_process_tables_for_test(false);
    result.unwrap();

    assert_eq!(
        broker.store().session(stale.id).unwrap().cleanup_state,
        crate::SessionCleanupState::Open,
        "a pass that cannot list processes closes nothing"
    );
    let (requested, completed) = broker.session_retirement_request_state().unwrap();
    assert_eq!(requested, request_generation);
    assert!(completed < requested, "the request stays pending");
    assert!(
        crate::stale_session_policy::process_table_denied_since(broker.store_ref(), now_ms())
            .is_some(),
        "the refusal is recorded for broker status"
    );

    // A worker that can list processes then closes it.
    broker
        .store()
        .meta_set(
            SESSION_RETIREMENT_STATE_KEY,
            &serde_json::to_string(&SessionRetirementRequestState::default()).unwrap(),
        )
        .unwrap();
    let request_generation = broker
        .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
        .unwrap()
        .expect("a fresh request is queued");
    broker
        .run_session_retirement_recovery_worker_loop(
            request_generation,
            Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
            Some(Duration::from_secs(5)),
        )
        .unwrap();
    assert_eq!(
        broker.store().session(stale.id).unwrap().cleanup_state,
        crate::SessionCleanupState::Closed
    );
}

#[cfg(unix)]
#[test]
fn zero_artifact_budget_queues_retirement_even_when_gc_lock_is_busy() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let stale = broker
        .start_worktree("zero-budget retirement candidate", None)
        .unwrap();
    age_open_session_for_retirement(&mut broker, stale.id, Path::new(&stale.worktree_path));
    broker
        .store()
        .meta_set(
            SESSION_RETIREMENT_STATE_KEY,
            &serde_json::to_string(&SessionRetirementRequestState::default()).unwrap(),
        )
        .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_STAMP_KEY, &now_ms().to_string())
        .unwrap();
    let policy = load_retention_policy(root).unwrap();
    let lock = GcLock::acquire(root).unwrap();

    let (outcome, entries) = broker
        .sweep_artifacts_autonomously_with_progress(&policy, ArtifactSweepScope::Inline)
        .unwrap();
    assert!(outcome.complete);
    assert!(outcome.auto_cleanup.is_none());
    assert_eq!(entries, 0);
    assert!(
        broker.session_retirement_recovery_requested().unwrap(),
        "the no-cache pass leaves an independent retirement request while another GC holds the lock"
    );
    let request_generation = broker.session_retirement_request_state().unwrap().0;
    assert!(request_generation > 0);
    drop(lock);

    broker
        .run_session_retirement_recovery_worker_loop(
            request_generation,
            Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
            Some(Duration::from_secs(5)),
        )
        .unwrap();
    assert_eq!(
        broker.store().session(stale.id).unwrap().cleanup_state,
        crate::SessionCleanupState::Closed
    );
    assert_eq!(
        broker.session_retirement_request_state().unwrap(),
        (request_generation, request_generation),
        "the worker completes only the queued generation"
    );
}

/// A retirement pass takes the GC lock too: while a foreground command
/// waits for it, the retirement worker gives the rest of its tranche up
/// instead of taking the lock, and the request stays for a later run.
#[cfg(unix)]
#[test]
fn session_retirement_yields_to_a_waiting_foreground_command() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let stale = broker
        .start_worktree("retirement yields to a waiter", None)
        .unwrap();
    age_open_session_for_retirement(&mut broker, stale.id, Path::new(&stale.worktree_path));
    broker
        .store()
        .meta_set(
            SESSION_RETIREMENT_STATE_KEY,
            &serde_json::to_string(&SessionRetirementRequestState::default()).unwrap(),
        )
        .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_STAMP_KEY, &now_ms().to_string())
        .unwrap();
    let policy = load_retention_policy(root).unwrap();
    let lock = GcLock::acquire(root).unwrap();
    broker
        .sweep_artifacts_autonomously_with_progress(&policy, ArtifactSweepScope::Inline)
        .unwrap();
    drop(lock);
    let request_generation = broker.session_retirement_request_state().unwrap().0;
    assert!(request_generation > 0);

    let mut waiter = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let waiters = gc_lock_waiters_dir(root, true).unwrap();
    std::fs::write(waiters.join(waiter.id().to_string()), b"").unwrap();
    let result = broker.run_session_retirement_recovery_worker_loop(
        request_generation,
        Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
        Some(Duration::from_millis(600)),
    );
    let _ = waiter.kill();
    let _ = waiter.wait();
    result.unwrap();
    assert_ne!(
        broker.store().session(stale.id).unwrap().cleanup_state,
        crate::SessionCleanupState::Closed,
        "no retirement pass ran while the command waited"
    );
    let (requested, completed) = broker.session_retirement_request_state().unwrap();
    assert_eq!(requested, request_generation);
    assert!(completed < request_generation, "the request stays");
}

/// A repository with one open session past the abandonment window and a
/// queued retirement request, for the retirement lock tests.
#[cfg(unix)]
fn queued_retirement_fixture(
    label: &str,
) -> (
    tempfile::TempDir,
    crate::test_storage::TestStorage,
    crate::Broker,
    crate::Session,
    i64,
) {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().to_path_buf();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let stale = broker.start_worktree(label, None).unwrap();
    age_open_session_for_retirement(&mut broker, stale.id, Path::new(&stale.worktree_path));
    broker
        .store()
        .meta_set(
            SESSION_RETIREMENT_STATE_KEY,
            &serde_json::to_string(&SessionRetirementRequestState::default()).unwrap(),
        )
        .unwrap();
    let policy = load_retention_policy(&root).unwrap();
    let generation = broker
        .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
        .unwrap()
        .expect("a retirement request is queued");
    (temporary, storage, broker, stale, generation)
}

/// The retirement pass's GC-lock wait never takes the lock ahead of a
/// foreground command that announced it waits: with a waiter's notice
/// present the pass does not run, even once the lock is free, and says
/// it yielded.
#[cfg(unix)]
#[test]
fn a_retirement_pass_never_takes_the_lock_ahead_of_a_waiting_command() {
    let (temporary, _storage, mut broker, stale, generation) =
        queued_retirement_fixture("retirement behind a waiting command");
    let root = temporary.path();
    let held = GcLock::acquire(root).unwrap();
    let mut waiter = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let waiters = gc_lock_waiters_dir(root, true).unwrap();
    std::fs::write(waiters.join(waiter.id().to_string()), b"").unwrap();
    drop(held);

    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    let mut yielded = false;
    let pass = broker.session_retirement_recovery_pass(
        generation,
        Instant::now() + Duration::from_secs(2),
        &mut yielded,
    );
    drop(installed);
    let _ = waiter.kill();
    let _ = waiter.wait();
    assert!(pass.unwrap().is_none(), "no retirement pass ran");
    assert!(yielded);
    let counts = recorder.totals().1;
    assert_eq!(
        counts.get("session_retirement_gc_lock_yielded_to_foreground"),
        Some(&1)
    );
    assert_eq!(counts.get("session_retirement_gc_lock_busy"), None);
    assert_ne!(
        broker.store().session(stale.id).unwrap().cleanup_state,
        crate::SessionCleanupState::Closed
    );
    let (requested, completed) = broker.session_retirement_request_state().unwrap();
    assert_eq!(requested, generation);
    assert!(completed < generation, "the request stays");
}

/// The worker's retirement share runs, and closes a session past the
/// window, while another repository's worker keeps the host deleter
/// slot: closing deletes nothing, so it does not wait for the slot.
#[cfg(unix)]
#[test]
fn retirement_runs_while_another_worker_holds_the_deleter_slot() {
    let (_temporary, _storage, mut broker, stale, generation) =
        queued_retirement_fixture("retirement beside a deleting worker");
    let host = tempfile::tempdir().unwrap();
    let other = match wait_for_host_deleter_slot(
        Some(host.path()),
        Duration::ZERO,
        Duration::from_millis(1),
        |_| unreachable!("a zero wait never sleeps"),
    )
    .0
    {
        HostDeleterSlot::Held(lock) => lock,
        _ => panic!("another worker deletes"),
    };
    let scope = unattended_pacing::install(
        unattended_pacing::UnattendedPacer::new(
            unattended_pacing::UnlinkRate::Unlimited,
            Box::new(unattended_pacing::FakeClock::new()),
            Box::new(unattended_pacing::Scripted {
                samples: vec![unattended_pacing::PressureSample::default()],
                reads: Default::default(),
            }),
        )
        .with_host_directory(Some(host.path().to_path_buf())),
    );
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    broker
        .run_worker_retirement_share(generation, Instant::now())
        .unwrap();
    drop(installed);
    let busy = unattended_pacing::current_summary(0)
        .unwrap()
        .host_slot_busy;
    drop(scope);
    drop(other);
    assert_eq!(
        broker.store().session(stale.id).unwrap().cleanup_state,
        crate::SessionCleanupState::Closed
    );
    assert_eq!(busy, 0, "the share never asked for the slot");
    let counts = recorder.totals().1;
    assert_eq!(counts.get("artifact_worker_host_slot_pin_busy"), None);
    assert!(counts.contains_key("artifact_worker_retirement_share_used"));
}

/// A GC lock another process keeps through the pass's bounded wait
/// defers retirement for one minute, not ten.
#[cfg(unix)]
#[test]
fn a_held_gc_lock_defers_retirement_for_one_minute() {
    let (temporary, _storage, mut broker, stale, generation) =
        queued_retirement_fixture("retirement behind a held lock");
    let held = GcLock::acquire(temporary.path()).unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    let before = now_ms();
    broker
        .run_session_retirement_recovery_worker_loop(
            generation,
            Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
            Some(Duration::from_millis(400)),
        )
        .unwrap();
    let after = now_ms();
    drop(installed);
    drop(held);
    assert_eq!(
        recorder.totals().1.get("session_retirement_gc_lock_busy"),
        Some(&1)
    );
    assert_ne!(
        broker.store().session(stale.id).unwrap().cleanup_state,
        crate::SessionCleanupState::Closed
    );
    let (_, state) = broker.load_session_retirement_state().unwrap();
    assert_eq!(state.requested_generation, generation);
    assert!(state.completed_generation < generation);
    assert!(
        state.retry_after_ms >= before + SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS
            && state.retry_after_ms <= after + SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS,
        "{state:?}"
    );
    assert_eq!(SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS, 60_000);
}

#[test]
fn stale_session_retirement_completion_cannot_ack_a_newer_cas_generation() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let policy = load_retention_policy(root).unwrap();
    let lock = GcLock::acquire(root).unwrap();

    let generation = broker
        .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
        .unwrap()
        .expect("request CAS must not wait for the lifecycle lock");
    let (raw, mut state) = broker.load_session_retirement_state().unwrap();
    state.requested_generation = generation.checked_add(1).unwrap();
    state.completed_generation = generation.saturating_sub(1);
    state.retry_after_ms = 123;
    assert!(
        broker
            .store_session_retirement_state(raw.as_deref(), &state)
            .unwrap()
    );

    broker
        .complete_session_retirement_request(generation)
        .unwrap();
    let (_, after) = broker.load_session_retirement_state().unwrap();
    assert_eq!(after.requested_generation, generation + 1);
    assert_eq!(after.completed_generation, generation - 1);
    assert_eq!(after.retry_after_ms, 123);

    let invalid_state = SessionRetirementRequestState {
        version: SESSION_RETIREMENT_STATE_VERSION.saturating_add(1),
        requested_generation: generation + 2,
        completed_generation: generation + 1,
        retry_after_ms: 0,
    };
    let invalid_raw = serde_json::to_string(&invalid_state).unwrap();
    broker
        .store()
        .meta_set(SESSION_RETIREMENT_STATE_KEY, &invalid_raw)
        .unwrap();
    assert_eq!(
        broker
            .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
            .unwrap(),
        None,
        "an unknown state version is not reset into retirement authority"
    );
    assert_eq!(
        broker.session_retirement_recovery_state().unwrap(),
        None,
        "an invalid private lane does not claim a pending or completed request"
    );
    assert_eq!(
        broker
            .store()
            .meta_get(SESSION_RETIREMENT_STATE_KEY)
            .unwrap()
            .as_deref(),
        Some(invalid_raw.as_str()),
        "unknown state remains fail-closed and inspectable"
    );
    drop(lock);
}
