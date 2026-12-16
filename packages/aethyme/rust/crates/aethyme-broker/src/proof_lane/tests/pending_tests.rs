use std::path::Path;

use super::{commit, repo_with};
use crate::proof_lane::config::ProofConfig;
use crate::proof_lane::pending::{self, MAX_AGE_MS, PENDING_SCHEMA, PendingRequest};
use crate::proof_lane::run::{MAX_EXTRA_PASSES, ProofRequest, run, run_claiming};

fn enabled() -> ProofConfig {
    ProofConfig {
        enabled: true,
        risk_paths: vec!["src/**".into()],
        ..ProofConfig::default()
    }
}

fn request(root: &Path, head: &str) -> ProofRequest {
    ProofRequest {
        main_root: root.to_path_buf(),
        checkout: root.to_path_buf(),
        session_id: Some(7),
        pr: None,
        session_base: Some("HEAD".into()),
        base: None,
        head: head.into(),
        scratch: root.join("scratch"),
    }
}

fn write_pending(root: &Path, head: &str, age_ms: i64) {
    let file = PendingRequest {
        schema: PENDING_SCHEMA.into(),
        head: head.into(),
        session: Some(7),
        requested_at: crate::audit::format_utc_ms(crate::clock::epoch_ms() - age_ms),
    };
    let dir = crate::file_lock::repository_run_directory(root).unwrap();
    std::fs::write(
        dir.join("proof-pending.json"),
        serde_json::to_vec(&file).unwrap(),
    )
    .unwrap();
}

fn pending_file(root: &Path) -> std::path::PathBuf {
    root.join(".aethyme/run/proof-pending.json")
}

fn hold_run_lock(root: &Path) -> crate::file_lock::ExclusiveFileLock {
    let run_dir = crate::file_lock::repository_run_directory(root).unwrap();
    crate::file_lock::ExclusiveFileLock::try_acquire(
        crate::file_lock::open_lock_file(&run_dir.join("proof-run.lock")).unwrap(),
    )
    .unwrap()
    .unwrap()
}

#[test]
fn a_busy_lock_records_a_pending_request_and_the_latest_wins() {
    let (dir, first) = repo_with(&[("src/a.py", "x = 1\n")]);
    let root = dir.path().canonicalize().unwrap();
    let second = commit(&root, &[("src/a.py", "x = 2\n")]);
    let held = hold_run_lock(&root);
    let report = run(&enabled(), &request(&root, &first), false);
    assert_eq!(report.status, "already_running");
    assert!(report.pending_recorded);
    let stored: PendingRequest =
        serde_json::from_slice(&std::fs::read(pending_file(&root)).unwrap()).unwrap();
    assert_eq!(
        (stored.head.as_str(), stored.session),
        (first.as_str(), Some(7))
    );
    assert_eq!(stored.schema, PENDING_SCHEMA);
    run(&enabled(), &request(&root, &second), false);
    let stored: PendingRequest =
        serde_json::from_slice(&std::fs::read(pending_file(&root)).unwrap()).unwrap();
    assert_eq!(stored.head, second, "coalescing keeps the latest request");
    // A dry run never leaves a request behind.
    std::fs::remove_file(pending_file(&root)).unwrap();
    run(&enabled(), &request(&root, &first), true);
    assert!(!pending_file(&root).exists());
    drop(held);
}

#[test]
fn a_finishing_run_claims_the_pending_head_and_runs_it() {
    let (dir, first) = repo_with(&[("src/a.py", "x = 1\n")]);
    let root = dir.path().canonicalize().unwrap();
    let second = commit(&root, &[("src/a.py", "x = 2\n")]);
    write_pending(&root, &first, 1_000);
    let report = run(&enabled(), &request(&root, &second), false);
    assert_eq!(report.status, "completed");
    assert_eq!(report.pending_claimed, 1);
    assert_eq!(report.plan.unwrap().head.as_deref(), Some(first.as_str()));
    assert!(!pending_file(&root).exists());
    // A request for the head just proven has nothing left to do.
    write_pending(&root, &second, 1_000);
    let report = run(&enabled(), &request(&root, &second), false);
    assert_eq!(report.pending_claimed, 0);
    assert!(!pending_file(&root).exists());
}

#[test]
fn a_stale_pending_request_is_dropped_not_run() {
    let (dir, first) = repo_with(&[("src/a.py", "x = 1\n")]);
    let root = dir.path().canonicalize().unwrap();
    let second = commit(&root, &[("src/a.py", "x = 2\n")]);
    write_pending(&root, &first, MAX_AGE_MS + 60_000);
    let report = run(&enabled(), &request(&root, &second), false);
    assert_eq!(report.pending_claimed, 0);
    assert!(!pending_file(&root).exists());
}

#[test]
fn one_process_runs_at_most_three_extra_passes_and_leaves_the_rest() {
    let (dir, _) = repo_with(&[("src/a.py", "x = 1\n")]);
    let root = dir.path().canonicalize().unwrap();
    // Another trigger keeps leaving a request, as a concurrent writer would.
    // Each claim removes the file and, in the same step, the next request
    // arrives: no thread, no sleep, no timing between a claim and the next
    // write, so the bound is the only thing that can stop the loop.
    let claims = std::cell::Cell::new(0u64);
    let next = |n: u64| write_pending(&root, &format!("head-{n}"), 0);
    next(0);
    let report = run_claiming(&enabled(), &request(&root, "HEAD"), false, &|ran_head| {
        let claimed = pending::claim(&root, ran_head, crate::clock::epoch_ms());
        claims.set(claims.get() + 1);
        next(claims.get());
        claimed
    });
    assert_eq!(report.pending_claimed, MAX_EXTRA_PASSES);
    assert_eq!(
        claims.get(),
        u64::from(MAX_EXTRA_PASSES),
        "the loop stops at the bound without asking again"
    );
    assert!(
        pending_file(&root).exists(),
        "the rest waits for the next trigger"
    );
}

#[test]
fn claiming_reads_the_pending_head_and_removes_the_file() {
    let (dir, _) = repo_with(&[("src/a.py", "x = 1\n")]);
    let root = dir.path().canonicalize().unwrap();
    pending::record(&root, "abc", Some(3), crate::clock::epoch_ms()).unwrap();
    let claimed = pending::claim(&root, "other", crate::clock::epoch_ms()).unwrap();
    assert_eq!((claimed.head.as_str(), claimed.session), ("abc", Some(3)));
    assert!(pending::claim(&root, "other", crate::clock::epoch_ms()).is_none());
    std::fs::write(pending_file(&root), "not json").unwrap();
    assert!(pending::claim(&root, "other", crate::clock::epoch_ms()).is_none());
    assert!(!pending_file(&root).exists());
}
