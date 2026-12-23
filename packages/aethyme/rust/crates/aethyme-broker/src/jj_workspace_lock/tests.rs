use super::{HOLDER_FILE, Holder, Patience, acquire, read_holder};
use std::time::{Duration, Instant};

#[test]
fn a_waiter_names_the_holder_and_the_record_goes_with_the_lock() {
    let root = tempfile::tempdir().unwrap();
    let record = root.path().join(".aethyme/run").join(HOLDER_FILE);
    let held = acquire(
        root.path(),
        "workspace add",
        Patience::Total(Duration::ZERO),
    )
    .unwrap();
    assert_eq!(read_holder(&record).unwrap().pid, std::process::id());
    let error = acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap_err();
    assert!(error.contains("stayed busy") && error.contains("jj-workspace.lock"));
    assert!(
        error.contains(&format!("workspace add (pid {}) for", std::process::id())),
        "{error}"
    );
    drop(held);
    assert!(!record.exists());
    acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap();
}

/// A queue that moves keeps its waiters; the same time behind one holder
/// makes them give up.
#[test]
fn patience_per_holder_starts_again_when_the_holder_changes() {
    let root = tempfile::tempdir().unwrap();
    let record = root.path().join(".aethyme/run").join(HOLDER_FILE);
    let _held = acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap();
    let limit = Duration::from_millis(1_500);
    let started = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for pid in 1..=2 {
                std::thread::sleep(Duration::from_millis(700));
                let next = Holder {
                    pid,
                    purpose: "workspace add".into(),
                    since_ms: crate::clock::epoch_ms(),
                };
                std::fs::write(&record, serde_json::to_string(&next).unwrap()).unwrap();
            }
        });
        let error = acquire(root.path(), "a test", Patience::PerHolder(limit)).unwrap_err();
        assert!(error.contains("(pid 2)"), "{error}");
    });
    assert!(started.elapsed() >= Duration::from_millis(1_400) + limit);
}
