//! The GC lock and the notices of those who wait for it.

use super::*;

/// Resuming a confirmed journal inside a broker open fails fast on a held
/// GC lock and announces nothing: only the operator's `gc apply` waits.
#[test]
fn a_journal_resume_fails_fast_on_a_held_gc_lock_without_a_notice() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, mut broker) = pacing_fixture_broker(root.path());
    let held = GcLock::acquire(root.path()).unwrap();
    let started = Instant::now();
    let error = broker
        .gc_apply_bounded(&"a".repeat(64), Some(25))
        .unwrap_err();
    let elapsed = started.elapsed();
    drop(held);
    assert!(matches!(error, BrokerOpError::GcLocked { .. }), "{error:?}");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    let notices = root.path().join(".aethyme/run").join(GC_LOCK_WAITERS_DIR);
    assert!(
        std::fs::read_dir(&notices)
            .ok()
            .is_none_or(|mut entries| entries.next().is_none()),
        "a broker open must not ask the worker to yield"
    );
}

/// The lock file never appears without its PID, and a PID-less lock file
/// is held while it is young (a holder still writing it) and stale only
/// once it is old.
#[test]
fn the_gc_lock_file_carries_its_pid_and_a_young_empty_one_is_held() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".aethyme")).unwrap();
    let path = root.path().join(".aethyme/gc.lock");
    let lock = GcLock::acquire(root.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap().trim(),
        std::process::id().to_string()
    );
    let leftovers = std::fs::read_dir(root.path().join(".aethyme"))
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".gc.lock."))
        .count();
    assert_eq!(leftovers, 0, "the staged PID file is removed");
    drop(lock);
    assert!(!path.exists());

    std::fs::write(&path, b"").unwrap();
    assert!(
        matches!(
            GcLock::acquire(root.path()),
            Err(BrokerOpError::GcLocked { .. })
        ),
        "a young empty lock file is being written"
    );
    let old = std::time::SystemTime::now() - GC_LOCK_FILE_WRITE_GRACE - Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let lock = GcLock::acquire(root.path()).expect("an old empty lock file is stale");
    drop(lock);
}

/// A temporary repository root with a real `.aethyme` directory.
#[cfg(unix)]
fn waiter_root() -> tempfile::TempDir {
    let temporary = tempfile::tempdir().unwrap();
    std::fs::create_dir(temporary.path().join(".aethyme")).unwrap();
    temporary
}

/// Only a fresh notice of a live process other than this one counts as a
/// waiting foreground command; a dead waiter's file is cleared, and a
/// notice is removed when its waiter stops waiting.
#[cfg(unix)]
#[test]
fn a_gc_lock_waiter_notice_counts_only_live_other_processes() {
    let temporary = waiter_root();
    let root = temporary.path();
    assert_eq!(foreground_gc_lock_waiter(root), None, "no directory");
    let own = GcLockWaiterNotice::announce(root).expect("announced");
    assert!(own.path.is_file());
    assert_eq!(
        foreground_gc_lock_waiter(root),
        None,
        "this process is not a waiter"
    );
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let directory = gc_lock_waiters_dir(root, false).unwrap();
    let child_file = directory.join(child.id().to_string());
    std::fs::write(&child_file, b"").unwrap();
    // Something that is not an empty notice is never counted or removed.
    let stranger = directory.join("not-a-pid");
    std::fs::write(&stranger, b"x").unwrap();
    let seen = foreground_gc_lock_waiter(root);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(seen, Some(i64::from(child.id())));
    assert_eq!(
        foreground_gc_lock_waiter(root),
        None,
        "a dead waiter does not count"
    );
    assert!(!child_file.exists(), "and its file is cleared");
    assert!(stranger.is_file());
    let own_file = own.path.clone();
    drop(own);
    assert!(!own_file.exists());
}

/// A notice older than any foreground wait is stale even when its PID
/// belongs to a live process (a killed waiter whose PID was reused): it
/// is removed instead of disabling background removal.
#[cfg(unix)]
#[test]
fn a_stale_gc_lock_waiter_notice_expires() {
    let temporary = waiter_root();
    let root = temporary.path();
    let directory = gc_lock_waiters_dir(root, true).unwrap();
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let notice = directory.join(child.id().to_string());
    std::fs::write(&notice, b"").unwrap();
    let old = std::time::SystemTime::now() - GC_LOCK_WAITER_NOTICE_MAX_AGE - Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(&notice)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let seen = foreground_gc_lock_waiter(root);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(seen, None, "a stale notice does not count");
    assert!(!notice.exists(), "and is removed");
    assert!(GC_LOCK_WAITER_NOTICE_MAX_AGE > GC_LOCK_FOREGROUND_WAIT);
}

/// A foreground command waiting for a held GC lock announces itself for
/// as long as it waits, then takes the lock once it is released.
#[cfg(unix)]
#[test]
fn waiting_for_the_gc_lock_announces_the_waiter() {
    let temporary = waiter_root();
    let root = temporary.path().to_path_buf();
    let held = GcLock::acquire(&root).unwrap();
    let waiter_root = root.clone();
    let waiter = std::thread::spawn(move || {
        GcLock::acquire_waiting(&waiter_root, Duration::from_secs(20)).map(drop)
    });
    let notice = root
        .join(".aethyme/run")
        .join(GC_LOCK_WAITERS_DIR)
        .join(std::process::id().to_string());
    let mut announced = false;
    for _ in 0..80 {
        if notice.is_file() {
            announced = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(held);
    assert!(waiter.join().unwrap().is_ok(), "the waiter takes the lock");
    assert!(announced, "the waiter announced itself while it waited");
    assert!(!notice.exists(), "and withdrew the notice");
    // Without a holder there is nothing to wait for or announce.
    drop(GcLock::acquire_waiting(&root, Duration::from_secs(20)).unwrap());
    assert!(!notice.exists());
}

#[test]
fn explicit_sweep_reports_incomplete_until_gc_lock_is_released() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
        .unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
        .unwrap();

    let held = GcLock::acquire(root).unwrap();
    let report = broker.gc_sweep_artifacts().unwrap();
    assert!(
        !report.complete,
        "lock contention skipped inspection: {report:?}"
    );
    assert_eq!(report.directories_reclaimed, 0);
    assert!(report.auto_cleanup.is_none());
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("3"),
        "a skipped pass must not acknowledge pending recovery"
    );
    drop(held);

    let retry = broker.gc_sweep_artifacts().unwrap();
    assert!(
        retry.complete,
        "the unlocked namespace can be inspected: {retry:?}"
    );
}
