//! Which closed checkouts are retired, and what keeps one.

use super::*;

#[test]
fn retirement_uses_the_captured_host_for_all_three_repository_ledgers() {
    let (_owner, storage, mut broker) = fixture();
    let host = storage.host_state_dir();
    let repository = broker.main_root().to_string_lossy().into_owned();
    let (_session, _worktree) = closed(&mut broker, "private ledger", |_| {});

    // A prior pass in this broker's private state must drive both the
    // due check and the cumulative counters of the next pass.
    crate::storage_ledger::record_recovery_archive_usage(
        &host,
        &repository,
        crate::storage_ledger::RecoveryArchiveUsage {
            observed_at_ms: 1,
            evicted_total: 7,
            evicted_bytes_total: 123,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        broker.last_recovery_archive_bound().unwrap().observed_at_ms,
        1
    );

    let report = run(&mut broker);
    let counts = crate::storage_ledger::checkout_counts(&host);
    assert!(report.strip.backlog.observed_at_ms > 0);
    assert_eq!(
        counts[&repository].observed_at_ms,
        report.strip.backlog.observed_at_ms
    );
    assert!(crate::storage_ledger::session_scratch_usage(&host).contains_key(&repository));
    let archives = crate::storage_ledger::recovery_archive_usage(&host);
    let usage = &archives[&repository];
    assert!(usage.observed_at_ms > 1);
    assert_eq!(usage.evicted_total, 7 + usage.evicted);
    assert_eq!(usage.evicted_bytes_total, 123 + usage.evicted_bytes);
}

/// A clean checkout whose commits are all on the default branch is
/// retired without an archive: renamed into the trash, drained, the row
/// cleaned and the branch ref kept.
#[test]
fn a_clean_contained_checkout_is_retired_without_an_archive() {
    let (_owner, storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "clean", |_| {});

    let report = run(&mut broker);

    let fixture_lock = storage
        .host_state_dir()
        .join(crate::checkout_trash::DELETER_LOCK_FILE);
    assert!(fixture_lock.is_file(), "{fixture_lock:?}");
    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(retired_away(&worktree));
    assert!(is_cleaned(&broker, session.id));
    assert!(
        archives(&broker, session.id).is_empty(),
        "no archive needed"
    );
    assert_eq!(report.trash.entries_pending, 0, "{report:#?}");
    let root = broker.main_root().to_path_buf();
    git(
        &root,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/heads/{}", session.branch),
        ],
    );
}

/// Only a spawned session's checkout inside a broker-owned pool may go
/// into a trash; a checkout anywhere else is removed by Git as before.
#[test]
fn a_checkout_outside_a_broker_pool_is_never_trashed() {
    let (owner, _storage, mut broker) = fixture();
    let session = broker.start_worktree("pooled", None).unwrap();
    let elsewhere = owner.path().join("elsewhere");
    let root = broker.main_root().to_path_buf();
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "elsewhere",
            elsewhere.to_str().unwrap(),
        ],
    );
    let mut outside = session.clone();
    outside.worktree_path = elsewhere.to_string_lossy().into_owned();

    assert!(broker.trash_pool_for(&outside, &elsewhere).is_none());
    assert!(
        broker
            .trash_pool_for(&session, Path::new(&session.worktree_path))
            .is_some()
    );
    let mut adopted = session.clone();
    adopted.origin = crate::SessionOrigin::Adopted;
    assert!(
        broker
            .trash_pool_for(&adopted, Path::new(&session.worktree_path))
            .is_none()
    );
}

/// An open session's checkout is never touched, and a closed one a
/// process still uses is kept under that precondition.
#[test]
fn open_or_used_checkouts_are_never_touched() {
    let (_owner, _storage, mut broker) = fixture();
    let open = broker.start_worktree("still open", None).unwrap();
    let (used, used_worktree) = closed(&mut broker, "in use", |_| {});
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
            pid: std::process::id(),
            command: "build".into(),
            descriptor: "cwd".into(),
            file_type: Some("DIR".into()),
            path: std::fs::canonicalize(&used_worktree).unwrap(),
        }]),
    ));

    let report = run(&mut broker);

    assert_eq!(
        report.kept.get("process_using_checkout"),
        Some(&1),
        "{report:#?}"
    );
    assert!(used_worktree.exists());
    assert!(!is_cleaned(&broker, used.id));
    assert!(Path::new(&open.worktree_path).join("base.txt").exists());
    assert_eq!(report.examined, 1, "the open session is never judged");
}

/// The cheap checks come before the Git calls: a checkout a process
/// holds is kept as `process_using_checkout` even mid-rebase (the
/// operation-state Git call is never made for it), and the lap goes on
/// past it to retire the next checkout in the same run. The run
/// records how many the closed lap judged and why it stopped.
#[test]
fn a_held_checkout_is_kept_before_any_git_call_and_the_lap_moves_on() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let (held, held_worktree) = closed(&mut broker, "held mid rebase", |worktree| {
        std::fs::write(worktree.join("base.txt"), "session side\n").unwrap();
        git(worktree, &["commit", "-qam", "session side"]);
        std::fs::write(root.join("base.txt"), "main side\n").unwrap();
        git(&root, &["commit", "-qam", "main side"]);
        assert!(
            !git_status(worktree, &["rebase", "main"]),
            "the rebase conflicts"
        );
    });
    let (clean, clean_worktree) = closed(&mut broker, "clean after", |_| {});
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
            pid: std::process::id(),
            command: "Finder".into(),
            descriptor: "7".into(),
            file_type: Some("DIR".into()),
            path: std::fs::canonicalize(&held_worktree).unwrap(),
        }]),
    ));

    let report = run(&mut broker);

    assert_eq!(
        report.kept.get("process_using_checkout"),
        Some(&1),
        "{report:#?}"
    );
    assert_eq!(
        report.kept.get("operation_in_progress"),
        None,
        "{report:#?}"
    );
    assert!(
        !broker.checkout_retirement_in_progress().contains(&held.id),
        "the operation state was never asked"
    );
    assert!(held_worktree.exists());
    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(retired_away(&clean_worktree));
    assert!(is_cleaned(&broker, clean.id));
    assert_eq!(report.closed_examined, 2, "{report:#?}");
    assert_eq!(report.closed_stop, "lap_complete");
}

/// A rebase stopped on conflicts keeps the checkout: its state lives in
/// the registration and is neither in Git nor archived.
#[test]
fn a_checkout_mid_rebase_is_kept_untouched() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let (session, worktree) = closed(&mut broker, "mid rebase", |worktree| {
        std::fs::write(worktree.join("base.txt"), "session side\n").unwrap();
        git(worktree, &["commit", "-qam", "session side"]);
        std::fs::write(root.join("base.txt"), "main side\n").unwrap();
        git(&root, &["commit", "-qam", "main side"]);
        assert!(
            !git_status(worktree, &["rebase", "main"]),
            "the rebase conflicts"
        );
    });

    let report = run(&mut broker);

    assert_eq!(
        report.kept.get("operation_in_progress"),
        Some(&1),
        "{report:#?}"
    );
    assert!(worktree.join("base.txt").exists());
    assert!(!is_cleaned(&broker, session.id));
    assert!(
        broker
            .checkout_retirement_in_progress()
            .contains(&session.id)
    );
    let view = broker.status(crate::clock::epoch_ms()).unwrap();
    assert!(
        view.advice
            .iter()
            .any(|advice| advice.id == "cleanup.retire-operation-in-progress"
                && advice.session_id == Some(session.id))
    );
}

/// An ignored directory nothing catalogues as regenerable that holds no
/// file: the plan archives it as zero files ("nothing to preserve") and
/// the re-check under the claim now agrees, so the checkout is retired
/// instead of being kept as changed on every run.
#[test]
fn an_empty_unknown_ignored_directory_does_not_keep_a_clean_checkout() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "empty ignored directory", |worktree| {
        std::fs::create_dir_all(worktree.join("secrets.local/nested/deeper")).unwrap();
    });

    let report = run(&mut broker);

    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(retired_away(&worktree));
    assert!(is_cleaned(&broker, session.id));
    assert!(archives(&broker, session.id).is_empty());
}

/// A commit made after the plan keeps the checkout as `changed_head`.
#[test]
fn a_commit_after_the_plan_keeps_the_checkout_as_changed_head() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "late commit", |_| {});
    let late = worktree.clone();
    set_hook(Some(Box::new(move || {
        git(&late, &["commit", "--allow-empty", "-qm", "late commit"]);
    })));
    let report = run(&mut broker);
    set_hook(None);

    assert_eq!(report.kept.get("changed_head"), Some(&1), "{report:#?}");
    assert!(worktree.exists());
    assert!(!is_cleaned(&broker, session.id));
}

/// A session row that changed after the plan keeps the checkout as
/// `changed_session`.
#[test]
fn a_session_row_changed_after_the_plan_keeps_the_checkout_as_changed_session() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "late row change", |_| {});
    let database = broker.store_ref().db_path().to_path_buf();
    let session_id = session.id;
    set_hook(Some(Box::new(move || {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection.busy_timeout(Duration::from_secs(30)).unwrap();
        connection
            .execute(
                "UPDATE sessions SET worktree_path = worktree_path || '.moved' WHERE id = ?1",
                [session_id],
            )
            .unwrap();
    })));
    let report = run(&mut broker);
    set_hook(None);

    assert_eq!(report.kept.get("changed_session"), Some(&1), "{report:#?}");
    assert!(worktree.exists());
}

/// What an abandoned-merge fixture left behind.
struct AbandonedMerge {
    session: crate::Session,
    worktree: PathBuf,
}

/// Set `path`'s modification time two days back.
fn two_days_old(path: &Path) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(48 * 3_600))
        .unwrap();
}

/// A closed session left mid-merge: a conflicted file, an untracked
/// file, and a file staged then edited again (its staged version lives
/// only in the index). Every marker, the index, the reflog and the
/// changed files are two days old, and so is the session's activity.
fn abandoned_merge(broker: &mut crate::Broker) -> AbandonedMerge {
    let root = broker.main_root().to_path_buf();
    let (session, worktree) = closed(broker, "abandoned merge", |worktree| {
        std::fs::write(worktree.join("base.txt"), "session side\n").unwrap();
        git(worktree, &["commit", "-qam", "session side"]);
        std::fs::write(root.join("base.txt"), "main side\n").unwrap();
        git(&root, &["commit", "-qam", "main side"]);
        assert!(
            !git_status(worktree, &["merge", "main"]),
            "the merge conflicts"
        );
        std::fs::write(worktree.join("scratch.txt"), "untracked notes\n").unwrap();
        std::fs::write(worktree.join("extra.txt"), "staged version\n").unwrap();
        git(worktree, &["add", "extra.txt"]);
        std::fs::write(worktree.join("extra.txt"), "edited after staging\n").unwrap();
    });
    let git_dir = crate::git::checked_worktree_git_dir(&worktree)
        .unwrap()
        .unwrap();
    for path in [
        git_dir.join("MERGE_HEAD"),
        git_dir.join("index"),
        git_dir.join("logs/HEAD"),
        worktree.join("base.txt"),
        worktree.join("scratch.txt"),
        worktree.join("extra.txt"),
    ] {
        if path.exists() {
            two_days_old(&path);
        }
    }
    let old = crate::clock::epoch_ms() - 48 * 3_600_000;
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET last_activity_at = ?1, closed_at = ?1 WHERE id = ?2",
            rusqlite::params![old, session.id],
        )
        .unwrap();
    AbandonedMerge { session, worktree }
}

/// The operation archives written for `session_id`.
fn operation_archive(broker: &crate::Broker, session_id: i64) -> Option<PathBuf> {
    archives(broker, session_id).into_iter().find(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.contains("-operation-"))
    })
}

/// A working file edited recently keeps the checkout, however old the
/// merge markers are: someone may be resolving the conflicts.
#[test]
fn a_recently_edited_working_file_keeps_an_old_merge() {
    let (_owner, _storage, mut broker) = fixture();
    let fixture = abandoned_merge(&mut broker);
    std::fs::write(fixture.worktree.join("scratch.txt"), "still working\n").unwrap();

    let report = run(&mut broker);

    assert_eq!(
        report.kept.get("operation_in_progress"),
        Some(&1),
        "{report:#?}"
    );
    assert!(fixture.worktree.join("scratch.txt").is_file());
    assert!(operation_archive(&broker, fixture.session.id).is_none());
}
