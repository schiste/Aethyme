use std::time::{Duration, SystemTime};

use crate::proof_lane::sweep::{MAX_AGE, RUNS_DIR, sweep_old_runs};

fn aged(dir: &std::path::Path, age: Duration) {
    std::fs::File::open(dir)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
}

#[test]
fn sweep_removes_old_run_directories_and_keeps_fresh_ones_and_the_ledger() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join(RUNS_DIR);
    let old = runs.join("1-0");
    let fresh = runs.join("2-0");
    std::fs::create_dir_all(old.join("nested")).unwrap();
    std::fs::write(old.join("nested/REPORT.md"), "x").unwrap();
    std::fs::create_dir_all(&fresh).unwrap();
    aged(&old, MAX_AGE + Duration::from_secs(3_600));
    aged(&fresh, Duration::from_secs(60));
    let ledger = root.path().join(".aethyme/run/proof-ledger.ndjson");
    std::fs::write(&ledger, "{}\n").unwrap();
    aged(
        ledger.parent().unwrap(),
        MAX_AGE * 3,
    );

    assert_eq!(sweep_old_runs(root.path(), SystemTime::now()), 1);
    assert!(!old.exists());
    assert!(fresh.exists());
    assert!(ledger.exists());
    assert_eq!(sweep_old_runs(root.path(), SystemTime::now()), 0);
}

#[test]
fn sweep_never_follows_a_symlink_out_of_the_runs_directory() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("keep.txt"), "x").unwrap();
    aged(outside.path(), MAX_AGE * 3);
    let runs = root.path().join(RUNS_DIR);
    std::fs::create_dir_all(&runs).unwrap();
    std::os::unix::fs::symlink(outside.path(), runs.join("link")).unwrap();

    assert_eq!(sweep_old_runs(root.path(), SystemTime::now()), 0);
    assert!(outside.path().join("keep.txt").exists());
}

#[test]
fn sweep_without_a_runs_directory_removes_nothing() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(sweep_old_runs(root.path(), SystemTime::now()), 0);
}
