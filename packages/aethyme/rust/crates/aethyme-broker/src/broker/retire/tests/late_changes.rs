//! Processes and refusals that arrive after the plan.

use super::*;

/// The run's one observation decides: a process arriving after it does
/// not cost a second system-wide observation before the rename. The
/// rename goes ahead (on Unix a process keeps a working directory that
/// moved), and the deleter is what never deletes an entry in use.
#[test]
fn a_process_arriving_after_the_run_observation_does_not_stop_the_rename() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "late process", |_| {});
    let used = std::fs::canonicalize(&worktree).unwrap();
    set_hook(Some(Box::new(move || {
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "build".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: used.clone(),
            }]),
        ));
    })));
    let recorder = crate::phase_telemetry::Recorder::default();
    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };
    set_hook(None);

    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(retired_away(&worktree));
    assert!(is_cleaned(&broker, session.id));
    let counts = recorder.totals().1;
    assert_eq!(
        counts.get("checkout_retirement_process_snapshot").copied(),
        Some(1)
    );
    assert_eq!(
        counts.get("checkout_trash_run_process_use_reused").copied(),
        Some(1),
        "the rename reused the run's observation"
    );
}

/// Run with a private JJ recorder in a child so other tests retain their PATH.
#[test]
fn jj_retirement_defers_before_moving_and_retries() {
    use std::os::unix::fs::PermissionsExt as _;
    const MARKER: &str = "AETHYME_TEST_RETIRE_FORGET_RECORD";
    let Some(record) = std::env::var_os(MARKER) else {
        let bin = tempfile::tempdir().unwrap();
        let jj = bin.path().join("jj");
        let marker = bin.path().join("calls");
        std::fs::write(
            &jj,
            "#!/bin/sh\n[ \"$3 $4 $5 $6\" = '--ignore-working-copy workspace forget --' ] || exit 1\nprintf '%s\\n' \"$7\" >> \"$AETHYME_TEST_RETIRE_FORGET_RECORD\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&jj, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let paths = std::iter::once(bin.path().to_path_buf()).chain(std::env::split_paths(&path));
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "broker::retire::tests::late_changes::jj_retirement_defers_before_moving_and_retries",
                "--nocapture",
            ])
            .env(MARKER, &marker)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .output()
            .unwrap();
        assert!(output.status.success() && marker.is_file(), "{output:?}");
        return;
    };
    let record = PathBuf::from(record);
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "deferred jj", |_| {});
    let current = broker.store_ref().session(session.id).unwrap();
    std::fs::create_dir(worktree.join(".jj")).unwrap();
    let _lane = RetirementLaneScope::enter();
    let held =
        crate::vcs::WorkspaceForget::try_retirement(broker.main_root(), &current.branch).unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    let _installed = crate::phase_telemetry::install(recorder.clone());
    let failure = broker
        .remove_checkout_through_trash_classified(&current, &worktree, true)
        .unwrap_err();
    assert!(!failure.git_fallback);
    assert!(
        failure.error.to_string().contains("busy"),
        "{}",
        failure.error
    );
    assert_eq!(
        recorder.totals().1.get("checkout_retirement_jj_deferred"),
        Some(&1)
    );
    assert!(worktree.join("base.txt").is_file() && worktree.join(".jj").is_dir());
    assert!(git_status(&worktree, &["rev-parse", "--verify", "HEAD"]));
    assert!(broker.checkout_trash_rows().is_empty());
    assert!(!record.exists());

    drop(held);
    broker
        .remove_checkout_through_trash(&current, &worktree, true)
        .unwrap();
    assert!(!worktree.exists());
    assert_eq!(
        std::fs::read_to_string(record).unwrap(),
        format!("{}\n", current.branch.strip_prefix("agent/").unwrap())
    );
}

/// A worktree its user locked is kept, never removed synchronously by
/// Git inside the lane.
#[test]
fn a_refused_trash_move_keeps_the_checkout() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "user locked", |_| {});
    let root = broker.main_root().to_path_buf();
    git(
        &root,
        &[
            "worktree",
            "lock",
            "--reason",
            "mine",
            worktree.to_str().unwrap(),
        ],
    );
    let report = run(&mut broker);
    assert_eq!(report.kept.get("worktree_locked"), Some(&1), "{report:#?}");
    assert!(worktree.join("base.txt").exists());
    assert!(!is_cleaned(&broker, session.id));
    assert!(
        broker.checkout_retirement_owns(session.id),
        "the old lanes skip it"
    );
}
