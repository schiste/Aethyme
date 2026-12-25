use super::*;

fn fixture() -> (tempfile::TempDir, crate::test_storage::TestStorage, Broker) {
    let root = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "init",
            "--allow-empty",
        ],
    ] {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(root.path())
            .status()
            .unwrap();
        assert!(status.success());
    }
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root.path()).unwrap();
    // An open runs maintenance only once a managed checkout binds the
    // repository; the next one claims the first interval.
    broker.start_worktree("due check fixture", None).unwrap();
    drop(broker);
    let broker = storage.open(root.path()).unwrap();
    (root, storage, broker)
}

/// Run `action` and return the telemetry counts and the admissions it made.
fn observed(action: impl FnOnce()) -> (Vec<(String, u64)>, usize) {
    super::super::tests::ARTIFACT_WORKER_ADMISSION_ATTEMPTS
        .with(|attempts| attempts.borrow_mut().clear());
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    action();
    drop(installed);
    let counts = recorder.totals().1;
    (
        counts
            .iter()
            .map(|(name, count)| (name.to_string(), *count))
            .collect(),
        super::super::tests::ARTIFACT_WORKER_ADMISSION_ATTEMPTS
            .with(|attempts| attempts.borrow().len()),
    )
}

#[test]
fn an_ordinary_open_does_no_due_check_work_beyond_the_stamp() {
    let (root, storage, broker) = fixture();
    drop(broker);
    let (counts, admissions) = observed(|| drop(storage.open(root.path()).unwrap()));
    let count = |name: &str| counts.iter().find(|(n, _)| n == name).map(|(_, c)| *c);
    assert_eq!(admissions, 0);
    assert_eq!(count("worker_admission_not_due"), Some(1), "{counts:?}");
    for work in [
        "worker_admission_check_claimed",
        "worker_admission_cleanup_outbox",
        "worker_admission_compact_backfill",
        "worker_admission_due_checks_run",
    ] {
        assert_eq!(count(work), None, "{counts:?}");
    }
}

#[test]
fn overdue_work_is_admitted_by_exactly_one_of_the_next_opens() {
    let (root, storage, broker) = fixture();
    // A closed session records work: it does not wait out the interval.
    broker.request_checkout_retirement_run();
    drop(broker);
    let (counts, admissions) = observed(|| {
        drop(storage.open(root.path()).unwrap());
        drop(storage.open(root.path()).unwrap());
    });
    assert_eq!(admissions, 1, "{counts:?}");
}

#[test]
fn a_dead_checker_or_worker_delays_cleanup_by_one_interval_only() {
    let (root, _storage, mut broker) = fixture();
    request_due_check(broker.store_ref());
    let now = now_ms();
    // A checker that claimed and died holds only its interval.
    assert!(claim_due_check(broker.store_ref(), now));
    assert!(!claim_due_check(broker.store_ref(), now + 1));
    let later = now + DUE_CHECK_INTERVAL_MS;
    assert!(claim_due_check(broker.store_ref(), later));
    // A stamp written under a later clock does not stop checks.
    assert!(claim_due_check(
        broker.store_ref(),
        now - 10 * DUE_CHECK_INTERVAL_MS
    ));

    // While a worker lives nothing else starts; once it is gone, however it
    // ended, the same durable work is admitted.
    broker.request_checkout_retirement_run();
    let worker = try_artifact_sweep_worker_lock(root.path()).unwrap();
    assert!(worker.is_some());
    let (counts, _) = observed(|| {
        broker
            .admit_artifact_sweep_worker(root.path(), false)
            .unwrap()
    });
    assert!(
        !counts.iter().any(|(n, _)| n == "worker_admission_launch"),
        "{counts:?}"
    );
    drop(worker);
    let (counts, _) = observed(|| {
        broker
            .admit_artifact_sweep_worker(root.path(), false)
            .unwrap()
    });
    assert!(
        counts.iter().any(|(n, _)| n == "worker_admission_launch"),
        "{counts:?}"
    );
}
