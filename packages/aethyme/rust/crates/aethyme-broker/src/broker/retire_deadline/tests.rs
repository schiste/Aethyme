//! The retirement deadline against real Git checkouts.

use super::*;
use crate::broker::retire::CheckoutRetirementReport;
use std::process::Command;
use std::time::{Duration, Instant};

fn git(root: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    let git_keys = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| key.to_string_lossy().starts_with("GIT_"))
        .collect::<Vec<_>>();
    for key in git_keys {
        command.env_remove(key);
    }
    let output = command.args(args).current_dir(root).output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn git_ok(root: &Path, args: &[&str]) -> bool {
    let mut command = Command::new("git");
    let git_keys = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| key.to_string_lossy().starts_with("GIT_"))
        .collect::<Vec<_>>();
    for key in git_keys {
        command.env_remove(key);
    }
    command
        .args(args)
        .current_dir(root)
        .output()
        .unwrap()
        .status
        .success()
}

/// A repository with a local `origin`, no closed-checkout grace, and no
/// process using any checkout.
fn fixture() -> (
    tempfile::TempDir,
    crate::test_storage::TestStorage,
    crate::Broker,
) {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Deadline test"]);
    git(&root, &["config", "user.email", "deadline@example.invalid"]);
    std::fs::write(
        root.join(".gitignore"),
        "/.aethyme/\nsecrets.local\nbuild/\n",
    )
    .unwrap();
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    git(&root, &["add", ".gitignore", "base.txt"]);
    git(&root, &["commit", "-qm", "fixture"]);
    aethyme_testkit::ensure_origin(&root);
    git(&root, &["remote", "set-head", "origin", "main"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\nclosed_worktree_grace_hours = 0\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(&root).unwrap();
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));
    (owner, storage, broker)
}

fn closed(
    broker: &mut crate::Broker,
    label: &str,
    setup: impl FnOnce(&Path),
) -> (crate::Session, PathBuf) {
    let session = broker.start_worktree(label, None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    setup(&worktree);
    broker
        .close_abandoning_unpushed(session.id, "deadline fixture")
        .unwrap();
    (session, worktree)
}

fn run(broker: &mut crate::Broker) -> CheckoutRetirementReport {
    broker
        .run_checkout_retirement(Instant::now() + Duration::from_secs(600))
        .unwrap()
}

/// The closed session was closed `days` ago.
fn closed_days_ago(broker: &crate::Broker, session_id: i64, days: i64) {
    let at = crate::clock::epoch_ms() - days * 24 * 3_600_000;
    broker
        .store_ref()
        .connection()
        .execute(
            "UPDATE sessions SET closed_at = ?1 WHERE id = ?2",
            rusqlite::params![at, session_id],
        )
        .unwrap();
}

fn enforce(broker: &crate::Broker, on: bool) {
    broker
        .store_ref()
        .meta_set(FORCE_ENABLED_KEY, if on { "true" } else { "false" })
        .unwrap();
}

fn gone(worktree: &Path) -> bool {
    !worktree.exists() || super::super::tombstone::is_checkout_tombstone(worktree)
}

fn is_cleaned(broker: &crate::Broker, session_id: i64) -> bool {
    broker
        .store_ref()
        .session(session_id)
        .unwrap()
        .cleanup_state
        == crate::SessionCleanupState::Cleaned
}

fn hold_lease(broker: &mut crate::Broker, session_id: i64) {
    broker
        .store()
        .claim_lease(session_id, "src/held.rs", None)
        .unwrap();
}

fn snapshot_head(root: &Path, session_id: i64) -> String {
    git(
        root,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/aethyme/snapshots/{session_id}"),
        ],
    )
    .trim()
    .to_string()
}

fn kept(report: &CheckoutRetirementReport, code: &str) -> usize {
    report.kept.get(code).copied().unwrap_or(0)
}

#[test]
fn every_keep_code_is_in_the_class_the_table_gives_it() {
    use CodeClass::*;
    let table: &[(&[&str], CodeClass)] = &[
        (
            &[
                "process_using_checkout",
                "process_use_unknown",
                "artifact_use_contended",
                "worktree_locked",
                "snapshot_nested_repository",
                "snapshot_index_flags",
                "snapshot_submodule_unsaved",
                "snapshot_too_large",
                "snapshot_deadline",
                "snapshot_failed",
            ],
            HardStop,
        ),
        (
            &[
                "not_closed",
                "adopted",
                "adopted_recent",
                "adopted_foreign_tool",
                "adopted_outside_pool",
                "adopted_unregistered",
                "adopted_nested_worktree",
                "adopted_nested_repository",
                "adopted_pinned",
                "not_owned",
                "ownership_unknown",
                "open_session",
                "leftover_superseded",
                "checkout_missing",
            ],
            Scope,
        ),
        (
            &[
                "operation_in_progress",
                "operation_unresolved",
                "operations_unknown",
                "operation_state_unknown",
                "lease_held",
                "lease_unknown",
                "gate_running",
                "gates_unknown",
                "holder_alive",
                "holder_unknown",
                "open_session_unknown",
                "lifecycle_busy",
                "changed_session",
                "changed_head",
                "trash_refused",
                "workspace_lock_busy",
                "environments_unavailable",
                "deadline",
                "volume_turn_error",
                "volume_turn_unavailable",
                "sandboxed_context",
                "snapshot_environment_denied",
            ],
            Transient,
        ),
        (
            &[
                "plan_refused",
                "plan_context_unavailable",
                "inspection_failed",
                "inspection_deferred",
                "archive_too_large",
                "archive_failed",
                "archive_environment_denied",
                "archive_cleanup_failed",
                "archive_deferred",
                "changed_after_archive",
                "operation_archive_failed",
                "orphan_cleanup_refused",
                "out_of_time",
                "cut_short",
                "deferred_to_lane",
                "changed_ignored",
                "changed_uncommitted",
                "changed_unclean_other",
                "changed_unclean_unknown",
                "changed_stash",
                "changed_operation",
                "changed_policy_unavailable",
            ],
            Obsolete,
        ),
    ];
    for (codes, class) in table {
        for code in *codes {
            assert_eq!(classify(code), *class, "{code}");
        }
    }
}

#[test]
fn the_deadline_anchors_on_the_close_or_for_a_leftover_on_the_cleanup() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, _) = closed(&mut broker, "anchor", |_| {});
    let now = crate::clock::epoch_ms();
    let mut row = broker.store_ref().session(session.id).unwrap();
    row.closed_at = Some(now - 10 * 24 * 3_600_000);
    row.cleanup_state = crate::SessionCleanupState::Closed;
    assert!(Deadline::of(&row, now).past);
    row.closed_at = Some(now - 2 * 24 * 3_600_000);
    assert!(!Deadline::of(&row, now).past);
    // A leftover folder counts from the cleanup, not from the old close.
    row.closed_at = Some(now - 10 * 24 * 3_600_000);
    row.cleanup_state = crate::SessionCleanupState::Cleaned;
    row.cleanup_completed_at = Some(now - 3_600_000);
    assert!(!Deadline::of(&row, now).past);
    row.cleanup_completed_at = Some(now - 4 * 24 * 3_600_000);
    assert!(Deadline::of(&row, now).past);
    row.closed_at = None;
    row.cleanup_completed_at = None;
    assert!(!Deadline::of(&row, now).past, "no anchor, no deadline");
}

#[test]
fn a_transient_keep_overrides_only_past_the_deadline() {
    let mut inside = Deadline {
        age_ms: 0,
        past: false,
        overridden: Vec::new(),
        release_leases: false,
    };
    assert_eq!(
        inside.transient("lease_held"),
        Some(RetireOutcome::Kept("lease_held"))
    );
    assert!(inside.overridden.is_empty());
    let mut past = Deadline {
        age_ms: FORCE_AFTER_MS,
        past: true,
        overridden: Vec::new(),
        release_leases: false,
    };
    assert_eq!(past.transient("lease_held"), None);
    assert_eq!(past.transient("lease_held"), None);
    assert_eq!(past.overridden, vec!["lease_held"]);
}

/// Dirty, untracked, unpushed and ignored work: no archive, retired at
/// once once enforcement is on, and `start --reuse` brings every byte back
/// from the snapshot ref.
#[test]
fn a_dirty_checkout_is_snapshotted_retired_and_restored_on_reuse() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    enforce(&broker, true);
    let (session, worktree) = closed(&mut broker, "dirty", |worktree| {
        std::fs::write(worktree.join("committed.txt"), "unpushed commit\n").unwrap();
        git(worktree, &["add", "committed.txt"]);
        git(worktree, &["commit", "-qm", "unpushed"]);
        std::fs::write(worktree.join("base.txt"), "edited, not committed\n").unwrap();
        std::fs::write(worktree.join("staged.txt"), "staged\n").unwrap();
        git(worktree, &["add", "staged.txt"]);
        std::fs::write(worktree.join("notes.txt"), "untracked\n").unwrap();
        std::fs::write(worktree.join("secrets.local"), "ignored, disposable\n").unwrap();
        std::fs::create_dir_all(worktree.join("build")).unwrap();
        std::fs::write(worktree.join("build/out.bin"), vec![7_u8; 4096]).unwrap();
    });

    let report = run(&mut broker);

    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(gone(&worktree), "{report:#?}");
    assert!(is_cleaned(&broker, session.id));
    assert_eq!(kept(&report, "plan_refused"), 0);
    assert!(!snapshot_head(&root, session.id).is_empty());

    drop(crate::broker::take_last_checkout_restore());
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    let restored = crate::broker::take_last_checkout_restore().expect("a restore report");
    assert_eq!(restored.snapshot.as_ref().unwrap().status, "restored");
    assert_eq!(
        std::fs::read_to_string(worktree.join("base.txt")).unwrap(),
        "edited, not committed\n"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
        "untracked\n"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("committed.txt")).unwrap(),
        "unpushed commit\n"
    );
    assert!(
        git(&worktree, &["diff", "--cached", "--name-only"]).contains("staged.txt"),
        "the index came back"
    );
    assert!(
        !worktree.join("secrets.local").exists() && !worktree.join("build").exists(),
        "ignored content is disposable and never snapshotted"
    );
    git(
        &root,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/aethyme/snapshots/{}", session.id),
        ],
    );
}

/// A branch that moved onto a conflicting change since the removal: the
/// restore reports it, the checkout stays and the ref is kept.
#[test]
fn a_moved_branch_reports_the_conflict_and_keeps_the_snapshot_ref() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    enforce(&broker, true);
    let (session, worktree) = closed(&mut broker, "moved", |worktree| {
        std::fs::write(worktree.join("base.txt"), "session edit\n").unwrap();
    });
    let report = run(&mut broker);
    assert_eq!(report.retired_clean, 1, "{report:#?}");

    let scratch = root.parent().unwrap().join("branch-mover");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &scratch.to_string_lossy(),
            &session.branch,
        ],
    );
    std::fs::write(scratch.join("base.txt"), "someone else's edit\n").unwrap();
    git(&scratch, &["commit", "-qam", "moved"]);
    let tip = git(&scratch, &["rev-parse", "HEAD"]).trim().to_string();
    git(
        &root,
        &[
            "update-ref",
            &format!("refs/heads/{}", session.branch),
            &tip,
        ],
    );
    git(
        &root,
        &["worktree", "remove", "--force", &scratch.to_string_lossy()],
    );

    drop(crate::broker::take_last_checkout_restore());
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    let restored = crate::broker::take_last_checkout_restore().expect("a restore report");
    let snapshot = restored.snapshot.as_ref().unwrap();
    assert_eq!(
        snapshot.status, "snapshot_restore_conflicted",
        "{restored:?}"
    );
    assert!(snapshot.base_moved, "{restored:?}");
    assert!(snapshot.next_action.is_some());
    assert!(
        restored
            .lines()
            .iter()
            .any(|line| line.contains("snapshot_restore_conflicted"))
    );
    assert!(worktree.join("base.txt").exists(), "the checkout is there");
    git(
        &root,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/aethyme/snapshots/{}", session.id),
        ],
    );
}

/// Until enforcement is on, no dirty checkout is removed: it is counted.
#[test]
fn report_only_mode_keeps_a_dirty_checkout_and_counts_it() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "dirty report", |worktree| {
        std::fs::write(worktree.join("notes.txt"), "untracked\n").unwrap();
    });
    let clean = closed(&mut broker, "clean report", |_| {});
    enforce(&broker, false);
    assert!(!broker.retirement_force_enabled());
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };

    assert_eq!(kept(&report, "would_remove_dirty"), 1, "{report:#?}");
    assert!(worktree.join("notes.txt").exists());
    assert!(!is_cleaned(&broker, session.id));
    assert_eq!(
        recorder
            .totals()
            .1
            .get("checkout_retirement_would_remove_dirty")
            .copied(),
        Some(1)
    );
    assert!(gone(&clean.1), "a clean checkout still goes");
    enforce(&broker, true);
    broker.forget_keep(session.id);
    let enforced = run(&mut broker);
    assert_eq!(enforced.retired_clean, 1, "{enforced:#?}");
    assert!(gone(&worktree));
}

/// Retirement moves the checkout away and removes its artifact-use layout in
/// the same step, once nothing is left in the marker directory.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn retirement_removes_the_artifact_use_layout_of_the_checkout_it_moved() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "layout with retirement", |_| {});
    let runtime = broker
        .main_root()
        .join(".aethyme")
        .join("run")
        .join("artifact-use");
    // A producer that finished leaves its layout behind, with a settled marker
    // directory.
    drop(
        crate::file_lock::artifact_use::begin_artifact_use(
            broker.main_root(),
            &worktree,
            session.id,
            "test:finished-retirement-gate",
        )
        .unwrap(),
    );
    for entry in std::fs::read_dir(
        std::fs::read_dir(&runtime)
            .unwrap()
            .find_map(|entry| {
                let path = entry.unwrap().path();
                path.to_string_lossy().ends_with(".markers").then_some(path)
            })
            .unwrap(),
    )
    .unwrap()
    {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    assert!(std::fs::read_dir(&runtime).unwrap().count() > 0);

    let report = run(&mut broker);
    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(gone(&worktree));
    let left: Vec<_> = std::fs::read_dir(&runtime)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "layout left behind: {left:?}");
}

/// The run's open-file observation can be minutes old: the move looks again.
#[test]
fn a_stale_process_observation_is_taken_again_before_the_move() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "stale observation", |_| {});
    let mut run = broker
        .begin_checkout_retirement_run(Instant::now() + Duration::from_secs(600))
        .unwrap()
        .unwrap();
    run.process_use().unwrap();
    run.age_process_use_for_test(Duration::from_secs(600));
    let path = std::fs::canonicalize(&worktree).unwrap();
    super::super::retire::BEFORE_RETIRE_CLAIM.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move || {
            crate::session_holder::set_process_use_snapshot_for_tests(Some(
                crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                    pid: std::process::id(),
                    command: "Finder".into(),
                    descriptor: "cwd".into(),
                    file_type: Some("DIR".into()),
                    path: path.clone(),
                }]),
            ));
        }));
    });

    let outcome = broker.retire_closed_checkout(session.id, &mut run).unwrap();
    super::super::retire::BEFORE_RETIRE_CLAIM.with(|cell| *cell.borrow_mut() = None);

    assert_eq!(outcome, RetireOutcome::Kept("process_using_checkout"));
    assert!(worktree.exists());
}

/// A keep after the claim leaves the closed session's leases as they were.
#[test]
fn a_changed_tree_keep_does_not_release_the_leases() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "late edit leased", |_| {});
    hold_lease(&mut broker, session.id);
    enforce(&broker, true);
    closed_days_ago(&broker, session.id, 5);
    let late = worktree.clone();
    super::super::retire::BEFORE_RETIRE_CLAIM.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move || {
            std::fs::write(late.join("late.txt"), "after the snapshot\n").unwrap();
        }));
    });

    let report = run(&mut broker);
    super::super::retire::BEFORE_RETIRE_CLAIM.with(|cell| *cell.borrow_mut() = None);

    assert_eq!(kept(&report, "changed_tree"), 1, "{report:#?}");
    assert!(
        !broker
            .store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[session.id], crate::clock::epoch_ms())
            .unwrap()
            .is_empty(),
        "the lease is still held"
    );
}

/// What the old proofs refused (a stash, an operation, ignored files) no
/// longer blocks a retirement.
#[test]
fn obsolete_proofs_never_block() {
    let (_owner, _storage, mut broker) = fixture();
    enforce(&broker, true);
    let (session, worktree) = closed(&mut broker, "obsolete", |worktree| {
        std::fs::write(worktree.join("base.txt"), "stashed work\n").unwrap();
        git(worktree, &["stash", "push", "-q"]);
        std::fs::write(worktree.join("secrets.local"), "ignored\n").unwrap();
        std::fs::write(worktree.join("new.txt"), "untracked\n").unwrap();
    });

    let report = run(&mut broker);

    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(gone(&worktree));
    assert!(is_cleaned(&broker, session.id));
    for code in ["changed_stash", "changed_ignored", "changed_uncommitted"] {
        assert_eq!(kept(&report, code), 0, "{code}: {report:#?}");
    }
}

#[test]
fn a_transient_keep_holds_for_three_days_then_is_overridden() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let (session, worktree) = closed(&mut broker, "leased", |worktree| {
        std::fs::write(worktree.join("work.txt"), "unsaved\n").unwrap();
    });
    hold_lease(&mut broker, session.id);
    enforce(&broker, true);
    closed_days_ago(&broker, session.id, 2);

    let inside = run(&mut broker);
    assert_eq!(kept(&inside, "lease_held"), 1, "{inside:#?}");
    assert!(worktree.exists());
    assert!(broker.checkout_retirement_forced_for_test().is_empty());

    closed_days_ago(&broker, session.id, 4);
    // The remembered keep backs off for an hour; a changed checkout or the
    // lifted condition judges again, so forget it as time passing would.
    broker.forget_keep(session.id);
    let past = run(&mut broker);
    assert_eq!(past.retired_forced, 1, "{past:#?}");
    assert!(gone(&worktree));
    assert!(is_cleaned(&broker, session.id));
    let forced = broker.checkout_retirement_forced_for_test();
    assert_eq!(forced[&session.id].codes, vec!["lease_held".to_string()]);
    assert!(forced[&session.id].age_ms >= FORCE_AFTER_MS);
    assert!(
        broker
            .store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[session.id], crate::clock::epoch_ms())
            .unwrap()
            .is_empty(),
        "the closed session's leases were released at the deadline"
    );
    git(
        &root,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/aethyme/snapshots/{}", session.id),
        ],
    );
}

#[test]
fn report_only_mode_removes_nothing_but_records_what_it_would_do() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "report", |_| {});
    hold_lease(&mut broker, session.id);
    closed_days_ago(&broker, session.id, 5);
    const { assert!(FORCE_ENABLED_DEFAULT) }; // enforcement is on since the report-only readout on the busiest repository (2026-12-04)
    enforce(&broker, false);
    assert!(!broker.retirement_force_enabled());

    let report = run(&mut broker);

    assert_eq!(kept(&report, "would_force"), 1, "{report:#?}");
    assert_eq!(report.retired_forced, 0);
    assert!(worktree.exists(), "nothing was removed");
    let would = broker.checkout_retirement_would_force_report();
    assert_eq!(would.len(), 1, "{would:?}");
    assert_eq!(would[0].session_id, session.id);
    assert_eq!(would[0].overridden_codes, vec!["lease_held".to_string()]);
    assert!(would[0].age_ms >= FORCE_AFTER_MS);
    assert!(broker.checkout_retirement_forced_for_test().is_empty());

    // Switching enforcement on retires it and clears the would-force entry.
    enforce(&broker, true);
    broker.forget_keep(session.id);
    let enforced = run(&mut broker);
    assert_eq!(enforced.retired_forced, 1, "{enforced:#?}");
    assert!(broker.checkout_retirement_would_force_report().is_empty());
}

#[test]
fn a_stopped_operation_is_kept_inside_the_window_and_removed_past_it() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let (session, worktree) = closed(&mut broker, "mid merge", |worktree| {
        std::fs::write(worktree.join("base.txt"), "session side\n").unwrap();
        git(worktree, &["commit", "-qam", "session side"]);
        std::fs::write(root.join("base.txt"), "main side\n").unwrap();
        git(&root, &["commit", "-qam", "main side"]);
        assert!(!git_ok(worktree, &["merge", "main"]), "the merge conflicts");
    });
    enforce(&broker, true);
    closed_days_ago(&broker, session.id, 1);

    let inside = run(&mut broker);
    assert_eq!(kept(&inside, "operation_in_progress"), 1, "{inside:#?}");
    assert!(worktree.exists());

    closed_days_ago(&broker, session.id, 4);
    broker.forget_keep(session.id);
    let past = run(&mut broker);
    assert_eq!(past.retired_forced, 1, "{past:#?}");
    assert!(gone(&worktree));
    let forced = broker.checkout_retirement_forced_for_test();
    assert_eq!(
        forced[&session.id].codes,
        vec!["operation_in_progress".to_string()]
    );
    // The operation state is in the envelope.
    let state = git(
        &root,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            &format!("refs/aethyme/snapshots/{}", session.id),
        ],
    );
    assert!(state.contains("git-state/MERGE_HEAD"), "{state}");
}

#[test]
fn a_live_process_blocks_even_past_the_deadline() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "in use", |_| {});
    enforce(&broker, true);
    closed_days_ago(&broker, session.id, 30);
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
            pid: std::process::id(),
            command: "Finder".into(),
            descriptor: "cwd".into(),
            file_type: Some("DIR".into()),
            path: std::fs::canonicalize(&worktree).unwrap(),
        }]),
    ));

    let report = run(&mut broker);

    assert_eq!(kept(&report, "process_using_checkout"), 1, "{report:#?}");
    assert_eq!(report.retired_forced + report.retired_clean, 0);
    assert!(worktree.exists());
    assert!(broker.checkout_retirement_forced_for_test().is_empty());
}

#[test]
fn an_unknown_process_use_blocks_even_past_the_deadline() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "unknown use", |_| {});
    enforce(&broker, true);
    closed_days_ago(&broker, session.id, 30);
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Incomplete {
            reason: "lsof could not run".into(),
            observed: Vec::new(),
        },
    ));

    let report = run(&mut broker);

    assert_eq!(kept(&report, "process_use_unknown"), 1, "{report:#?}");
    assert!(worktree.exists());
}

#[test]
fn a_snapshot_failure_blocks_even_past_the_deadline() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "nested", |worktree| {
        let nested = worktree.join("vendor-clone");
        std::fs::create_dir_all(&nested).unwrap();
        git(&nested, &["init", "-q"]);
        std::fs::write(nested.join("file.txt"), "its own history\n").unwrap();
    });
    enforce(&broker, true);
    closed_days_ago(&broker, session.id, 30);

    let report = run(&mut broker);

    assert_eq!(
        kept(&report, "snapshot_nested_repository"),
        1,
        "{report:#?}"
    );
    assert!(worktree.exists());
    assert!(broker.checkout_retirement_forced_for_test().is_empty());
}

#[test]
fn a_live_artifact_producer_blocks_even_past_the_deadline() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let (session, worktree) = closed(&mut broker, "producer", |_| {});
    enforce(&broker, true);
    closed_days_ago(&broker, session.id, 30);
    let _producer = match crate::file_lock::artifact_use::begin_artifact_use(
        &root,
        &worktree,
        session.id,
        "deadline-test",
    )
    .unwrap()
    {
        crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => producer,
        crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => return,
    };

    let report = run(&mut broker);

    assert_eq!(kept(&report, "artifact_use_contended"), 1, "{report:#?}");
    assert!(worktree.exists());
}

#[test]
fn a_worktree_lock_placed_by_someone_else_blocks_even_past_the_deadline() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let (session, worktree) = closed(&mut broker, "locked", |_| {});
    git(
        &root,
        &[
            "worktree",
            "lock",
            "--reason",
            "somebody else",
            &worktree.to_string_lossy(),
        ],
    );
    enforce(&broker, true);
    closed_days_ago(&broker, session.id, 30);

    let report = run(&mut broker);

    assert_eq!(kept(&report, "worktree_locked"), 1, "{report:#?}");
    assert!(worktree.exists());
}

/// A change between the snapshot and the claim refuses the removal; the
/// next pass snapshots the new state and retires it.
#[test]
fn a_tree_changed_after_the_snapshot_refuses_under_the_claim() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, worktree) = closed(&mut broker, "late edit", |_| {});
    let late = worktree.clone();
    super::super::retire::BEFORE_RETIRE_CLAIM.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move || {
            std::fs::write(late.join("late.txt"), "written after the snapshot\n").unwrap();
        }));
    });

    let report = run(&mut broker);
    super::super::retire::BEFORE_RETIRE_CLAIM.with(|cell| *cell.borrow_mut() = None);

    assert_eq!(kept(&report, "changed_tree"), 1, "{report:#?}");
    assert!(worktree.exists());
    assert!(late_file_survives(&worktree));
}

fn late_file_survives(worktree: &Path) -> bool {
    worktree.join("late.txt").is_file()
}

#[test]
fn the_pacer_caps_forced_removals_per_run() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "paced", |_| {});
    hold_lease(&mut broker, session.id);
    enforce(&broker, true);
    closed_days_ago(&broker, session.id, 9);
    let mut run = broker
        .begin_checkout_retirement_run(Instant::now() + Duration::from_secs(600))
        .unwrap()
        .unwrap();
    run.forced = FORCED_PER_RUN;

    let outcome = broker.retire_closed_checkout(session.id, &mut run).unwrap();

    assert_eq!(FORCED_PER_RUN, 20);
    assert_eq!(outcome, RetireOutcome::Kept("force_paced"));
    assert!(worktree.exists());
    run.forced = FORCED_PER_RUN - 1;
    hold_lease(&mut broker, session.id);
    let outcome = broker.retire_closed_checkout(session.id, &mut run).unwrap();
    assert_eq!(outcome, RetireOutcome::RetiredForced);
    assert_eq!(run.forced, FORCED_PER_RUN);
}

#[test]
fn a_refused_trash_move_is_told_apart_by_its_reason() {
    assert_eq!(
        trash_refusal_code("a process uses the checkout: Finder"),
        "process_using_checkout"
    );
    assert_eq!(
        trash_refusal_code("process use of the checkout is unknown"),
        "process_using_checkout"
    );
    assert_eq!(
        trash_refusal_code("the worktree is locked (x); its lock is somebody else's protection"),
        "worktree_locked"
    );
    assert_eq!(
        trash_refusal_code("environments bound to the checkout could not be destroyed: no store"),
        "environments_unavailable"
    );
    assert_eq!(
        trash_refusal_code("cannot move the checkout into the trash: Operation not permitted"),
        "trash_refused"
    );
}

/// Commits that the session branch does not contain keep the checkout in
/// report-only mode even when the tree is clean, and come back at H on reuse.
fn off_branch_round_trip(label: &str, setup: impl FnOnce(&Path, &str)) {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let main = git(&root, &["rev-parse", "main"]).trim().to_string();
    let (session, worktree) = closed(&mut broker, label, |worktree| {
        setup(worktree, &main);
    });
    let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
    assert!(!git_ok(
        &root,
        &["merge-base", "--is-ancestor", &head, &session.branch]
    ));

    enforce(&broker, false);
    let report = run(&mut broker);
    assert_eq!(kept(&report, "would_remove_dirty"), 1, "{report:#?}");
    assert!(worktree.exists(), "report-only keeps it");

    enforce(&broker, true);
    broker.forget_keep(session.id);
    let report = run(&mut broker);
    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(gone(&worktree));

    drop(crate::broker::take_last_checkout_restore());
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    let restored = crate::broker::take_last_checkout_restore().expect("a restore report");
    let snapshot = restored.snapshot.as_ref().unwrap();
    assert!(snapshot.off_branch, "{restored:?}");
    assert!(snapshot.next_action.is_some());
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), head);
    assert!(
        git(&worktree, &["log", "--format=%s", "-3"]).contains("local only"),
        "the commits are visible"
    );
    assert!(
        git_ok(
            &root,
            &[
                "rev-parse",
                "--verify",
                &format!("refs/heads/{}-restored", session.branch)
            ]
        ),
        "recreated on a -restored branch"
    );
}

#[test]
fn a_detached_checkout_with_local_commits_is_gated_then_restored_at_its_head() {
    off_branch_round_trip("detached", |worktree, _| {
        git(worktree, &["checkout", "-q", "--detach"]);
        std::fs::write(worktree.join("local.txt"), "x\n").unwrap();
        git(worktree, &["add", "local.txt"]);
        git(worktree, &["commit", "-qm", "local only"]);
    });
}

#[test]
fn a_force_moved_branch_is_gated_then_restored_at_its_head() {
    off_branch_round_trip("force moved", |worktree, main| {
        std::fs::write(worktree.join("local.txt"), "x\n").unwrap();
        git(worktree, &["add", "local.txt"]);
        git(worktree, &["commit", "-qm", "local only"]);
        let branch = git(worktree, &["rev-parse", "--abbrev-ref", "HEAD"])
            .trim()
            .to_string();
        git(worktree, &["checkout", "-q", "--detach"]);
        git(worktree, &["branch", "-f", &branch, main]);
    });
}

#[test]
fn a_clean_branch_at_head_is_still_removed_in_report_only_mode() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "branch at head", |worktree| {
        std::fs::write(worktree.join("local.txt"), "x\n").unwrap();
        git(worktree, &["add", "local.txt"]);
        git(worktree, &["commit", "-qm", "on the branch"]);
    });
    enforce(&broker, false);
    assert!(!broker.retirement_force_enabled());

    let report = run(&mut broker);

    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(gone(&worktree));
    assert!(is_cleaned(&broker, session.id));
}

#[test]
fn a_moved_base_names_the_saved_head_and_suggests_a_branch() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    enforce(&broker, true);
    let (session, worktree) = closed(&mut broker, "base moved", |worktree| {
        std::fs::write(worktree.join("base.txt"), "session edit\n").unwrap();
    });
    let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
    assert_eq!(run(&mut broker).retired_clean, 1);
    let scratch = root.parent().unwrap().join("branch-mover-2");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &scratch.to_string_lossy(),
            &session.branch,
        ],
    );
    std::fs::write(scratch.join("other.txt"), "someone else\n").unwrap();
    git(&scratch, &["add", "other.txt"]);
    git(&scratch, &["commit", "-qm", "moved"]);
    let tip = git(&scratch, &["rev-parse", "HEAD"]).trim().to_string();
    git(
        &root,
        &[
            "update-ref",
            &format!("refs/heads/{}", session.branch),
            &tip,
        ],
    );
    git(
        &root,
        &["worktree", "remove", "--force", &scratch.to_string_lossy()],
    );

    drop(crate::broker::take_last_checkout_restore());
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    let restored = crate::broker::take_last_checkout_restore().expect("a restore report");
    let snapshot = restored.snapshot.as_ref().unwrap();
    assert_eq!(snapshot.status, "base_moved", "{restored:?}");
    let next = snapshot.next_action.as_deref().unwrap();
    assert!(
        next.contains(&head) && next.contains("git switch -c"),
        "{next}"
    );
}

/// A sandboxed process neither snapshots nor removes: the checkout is kept as
/// `sandboxed_context`, the lap stands down after the first one (the others
/// are not judged), no snapshot is written, and the stand-down is noted for
/// `broker status` until an unsandboxed pass runs and retires it.
#[test]
fn a_sandboxed_process_keeps_the_checkout_without_a_snapshot() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    enforce(&broker, true);
    let (first, first_worktree) = closed(&mut broker, "sandboxed one", |worktree| {
        std::fs::write(worktree.join("notes.txt"), "untracked\n").unwrap();
    });
    let (second, second_worktree) = closed(&mut broker, "sandboxed two", |_| {});
    closed_days_ago(&broker, first.id, 30);
    closed_days_ago(&broker, second.id, 30);
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _sandboxed = crate::sandbox_context::SandboxedOverride::set(true);
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };

    assert_eq!(kept(&report, "sandboxed_context"), 1, "{report:#?}");
    assert_eq!(report.examined, 1, "the lap stood down: {report:#?}");
    assert!(first_worktree.exists() && second_worktree.exists());
    for id in [first.id, second.id] {
        assert!(
            !git_ok(
                &root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/aethyme/snapshots/{id}"),
                ],
            ),
            "no snapshot is taken in a sandbox"
        );
    }
    assert!(broker.checkout_retirement_forced_for_test().is_empty());
    let counts = recorder.totals().1;
    assert!(
        counts
            .get("checkout_retirement_sandboxed_skip")
            .copied()
            .unwrap_or(0)
            >= 1,
        "{counts:?}"
    );
    assert_eq!(
        counts
            .keys()
            .filter(|name| name.starts_with("checkout_snapshot_failed_"))
            .count(),
        0,
        "a stand-down is not a snapshot failure: {counts:?}"
    );
    assert!(
        broker.checkout_retirement_keeps().is_empty(),
        "a sandboxed stand-down is not remembered"
    );
    assert!(broker.checkout_retirement_sandboxed_at_ms().is_some());

    // The next pass is not sandboxed: it judges both and ends the note.
    let report = run(&mut broker);
    assert_eq!(
        report.retired_clean + report.retired_forced,
        2,
        "{report:#?}"
    );
    assert!(gone(&first_worktree) && gone(&second_worktree));
    assert!(broker.checkout_retirement_sandboxed_at_ms().is_none());
    assert!(
        broker.checkout_retirement_unsandboxed_lap_ms().is_some(),
        "the unsandboxed lap is recorded for `broker status`"
    );
}

/// A future caller cannot route the two snapshot-environment codes through
/// the deadline's override.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "never overridden")]
fn the_deadline_cannot_override_a_sandboxed_context() {
    let mut past = Deadline {
        age_ms: FORCE_AFTER_MS,
        past: true,
        overridden: Vec::new(),
        release_leases: false,
    };
    past.transient("sandboxed_context");
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "never overridden")]
fn the_deadline_cannot_override_an_environment_denied_snapshot() {
    let mut past = Deadline {
        age_ms: FORCE_AFTER_MS,
        past: true,
        overridden: Vec::new(),
        release_leases: false,
    };
    past.transient("snapshot_environment_denied");
}

/// `finish` and the other best-effort snapshot callers skip the snapshot in a
/// sandbox and count it.
#[test]
fn a_sandboxed_best_effort_snapshot_is_skipped_and_counted() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let (session, worktree) = closed(&mut broker, "best effort", |_| {});
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _sandboxed = crate::sandbox_context::SandboxedOverride::set(true);
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.snapshot_before_removal_within(&session, &worktree, Duration::from_secs(30));
    }
    let counts = recorder.totals().1;
    assert_eq!(
        counts.get("checkout_snapshot_skipped_sandboxed").copied(),
        Some(1),
        "{counts:?}"
    );
    assert!(
        !counts.contains_key("checkout_snapshot_created"),
        "{counts:?}"
    );
    assert!(!git_ok(
        &root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/aethyme/snapshots/{}", session.id),
        ],
    ));
}

#[test]
fn a_permission_refusal_is_environment_denied_and_never_a_hard_stop() {
    use crate::broker::snapshot::SnapshotError;
    for errno in [libc::EPERM, libc::EACCES] {
        let error = SnapshotError::from(std::io::Error::from_raw_os_error(errno));
        assert_eq!(error.cause(), "environment_denied");
        assert_eq!(snapshot_keep_code(&error), "snapshot_environment_denied");
    }
    let git_refusal = SnapshotError::from(crate::git::GitError::Git {
        args: "commit-tree".into(),
        stderr: "error: insufficient permission for adding an object to repository database".into(),
    });
    assert_eq!(git_refusal.cause(), "environment_denied");
    let other = SnapshotError::from(std::io::Error::from_raw_os_error(libc::ENOSPC));
    assert_eq!(other.cause(), "io");
    assert_eq!(snapshot_keep_code(&other), "snapshot_failed");
    assert_eq!(
        classify("snapshot_environment_denied"),
        CodeClass::Transient
    );
    assert!(matches!(
        snapshot_failure_outcome(&SnapshotError::EnvironmentDenied("x".into())),
        Ok(RetireOutcome::Kept("snapshot_environment_denied"))
    ));
}

/// A snapshot the environment refuses keeps the checkout even past the
/// deadline with enforcement on: it is transient (another context retries),
/// counted apart from the hard failures, and removal never goes ahead
/// without a snapshot.
#[test]
fn a_snapshot_the_environment_refuses_still_blocks_removal() {
    use std::os::unix::fs::PermissionsExt as _;
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    enforce(&broker, true);
    let (session, worktree) = closed(&mut broker, "denied", |worktree| {
        std::fs::write(worktree.join("notes.txt"), "untracked\n").unwrap();
    });
    closed_days_ago(&broker, session.id, 30);
    let common = root.join(".git");
    let indexes = common.join("aethyme-broker/indexes");
    std::fs::create_dir_all(&indexes).unwrap();
    std::fs::set_permissions(&indexes, std::fs::Permissions::from_mode(0o500)).unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };
    std::fs::set_permissions(&indexes, std::fs::Permissions::from_mode(0o700)).unwrap();

    assert_eq!(
        kept(&report, "snapshot_environment_denied"),
        1,
        "{report:#?}"
    );
    assert!(worktree.exists());
    assert!(broker.checkout_retirement_forced_for_test().is_empty());
    let counts = recorder.totals().1;
    assert_eq!(
        counts
            .get("checkout_snapshot_failed_environment_denied")
            .copied(),
        Some(1),
        "{counts:?}"
    );
    assert_eq!(
        counts.get("checkout_snapshot_failed_io"),
        None,
        "{counts:?}"
    );
    assert_eq!(
        counts.get("checkout_retirement_hard_stop_snapshot_failed"),
        None,
        "{counts:?}"
    );

    // Another context (the permission is back) takes the snapshot and then
    // removes it; the back-off does not hold it.
    broker.forget_keep(session.id);
    let report = run(&mut broker);
    assert_eq!(
        report.retired_forced + report.retired_clean,
        1,
        "{report:#?}"
    );
    assert!(gone(&worktree));
}

/// The checkout's Git registration removed, as an interrupted removal
/// leaves it: an orphan.
fn orphan(worktree: &Path) {
    let pointer = std::fs::read_to_string(worktree.join(".git")).unwrap();
    let admin = worktree.join(pointer.trim().strip_prefix("gitdir:").unwrap().trim());
    std::fs::remove_dir_all(&admin).unwrap();
}

/// An orphan (no Git registration) is snapshotted with the repository's Git
/// directory standing in, removed through the trash and brought back by
/// `start --reuse`, with the same rules as any other closed checkout.
#[test]
fn an_orphan_is_snapshotted_removed_and_restored_under_enforcement() {
    let (_owner, _storage, mut broker) = fixture();
    // Enforcement is switched on after the close: an inline retirement at
    // close would otherwise take the checkout before it is an orphan.
    let (session, worktree) = closed(&mut broker, "orphan", |worktree| {
        std::fs::write(worktree.join("notes.txt"), "unsaved\n").unwrap();
    });
    enforce(&broker, true);
    orphan(&worktree);
    assert!(
        broker
            .is_orphaned_worktree_of_this_repository_checked(&worktree)
            .unwrap()
    );
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };

    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert_eq!(kept(&report, "orphan_cleanup_refused"), 0, "{report:#?}");
    assert!(gone(&worktree));
    assert!(is_cleaned(&broker, session.id));
    let counts = recorder.totals().1;
    assert_eq!(
        counts.get("checkout_retirement_orphan_trashed").copied(),
        Some(1),
        "{counts:?}"
    );
    snapshot_head(broker.main_root(), session.id);

    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert_eq!(
        std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
        "unsaved\n"
    );
}

/// An orphan waits out the same deadline as a registered checkout (a
/// transient keep holds for three days, then is overridden), and a live
/// artifact producer stops it whatever its age.
#[test]
fn an_orphan_has_the_same_deadline_and_hard_stops() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "orphan deadline", |worktree| {
        std::fs::write(worktree.join("work.txt"), "unsaved\n").unwrap();
    });
    enforce(&broker, true);
    orphan(&worktree);
    hold_lease(&mut broker, session.id);
    closed_days_ago(&broker, session.id, 2);

    let inside = run(&mut broker);
    assert_eq!(kept(&inside, "lease_held"), 1, "{inside:#?}");
    assert!(worktree.exists());

    // Past the deadline, a live producer is still a hard stop.
    closed_days_ago(&broker, session.id, 30);
    broker.forget_keep(session.id);
    {
        let crate::file_lock::artifact_use::ArtifactUseScopeAdmission::Admitted(_producing) =
            crate::file_lock::artifact_use::begin_artifact_use_scope(broker.main_root(), &worktree)
                .unwrap()
        else {
            panic!("artifact-use scope admitted");
        };
        let stopped = run(&mut broker);
        assert_eq!(kept(&stopped, "artifact_use_contended"), 1, "{stopped:#?}");
        assert!(worktree.join("work.txt").exists());
    }

    broker.forget_keep(session.id);
    let past = run(&mut broker);
    assert_eq!(past.retired_forced, 1, "{past:#?}");
    assert!(gone(&worktree));
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert_eq!(
        std::fs::read_to_string(worktree.join("work.txt")).unwrap(),
        "unsaved\n"
    );
}

mod keep_refusal_tests;
