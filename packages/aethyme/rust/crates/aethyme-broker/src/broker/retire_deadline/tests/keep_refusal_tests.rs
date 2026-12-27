//! Closed checkouts the retirement judgement keeps, and the explicit cleanup
//! of one refuses: each keeps the checkout, its row and its files.

use super::*;

/// A closed session inside its deadline window.
struct Closed {
    _owner: tempfile::TempDir,
    _storage: crate::test_storage::TestStorage,
    broker: crate::Broker,
    session: crate::Session,
    worktree: PathBuf,
}

impl Closed {
    fn new() -> Self {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "kept checkout", |_| {});
        Self {
            _owner,
            _storage,
            broker,
            session,
            worktree,
        }
    }

    fn sql(&self, sql: &str) {
        let sql = sql.replace("{id}", &self.session.id.to_string());
        rusqlite::Connection::open(self.broker.store_ref().db_path())
            .unwrap()
            .execute_batch(&format!(
                "PRAGMA foreign_keys = OFF; PRAGMA legacy_alter_table = ON; {sql}"
            ))
            .unwrap();
    }

    fn judge(&mut self) -> RetireOutcome {
        let mut run = self
            .broker
            .begin_checkout_retirement_run(Instant::now() + Duration::from_secs(600))
            .unwrap()
            .unwrap();
        self.broker
            .retire_closed_checkout(self.session.id, &mut run)
            .unwrap()
    }

    /// Judged as `code`, with the checkout and its base file left in place.
    fn assert_kept(&mut self, code: &'static str) {
        assert_eq!(self.judge(), RetireOutcome::Kept(code));
        assert!(self.worktree.join("base.txt").is_file(), "{code}");
    }
}

#[test]
fn rows_that_may_not_be_retired_are_kept_for_their_reason() {
    let cases = [
        (
            "UPDATE sessions SET status = 'active', cleanup_state = 'open' WHERE id = {id}",
            "not_closed",
        ),
        (
            "UPDATE sessions SET origin = 'adopted', cleanup_state = 'cleaned' WHERE id = {id}",
            "adopted",
        ),
        // A newer closed row at the same path judges the folder instead.
        (
            "CREATE TEMP TABLE twin AS SELECT * FROM sessions WHERE id = {id}; \
             UPDATE twin SET id = id + 1000, branch = branch || '-twin', closed_at = closed_at + 1; \
             INSERT INTO sessions SELECT * FROM twin",
            "leftover_superseded",
        ),
        ("ALTER TABLE leases RENAME TO leases_away", "lease_unknown"),
        (
            "ALTER TABLE coordinated_operations RENAME TO operations_away",
            "operations_unknown",
        ),
    ];
    for (sql, code) in cases {
        let mut case = Closed::new();
        case.sql(sql);
        case.assert_kept(code);
    }
}

#[test]
fn a_checkout_that_is_elsewhere_or_unreadable_is_kept() {
    // The row points at a folder the broker did not make.
    let mut case = Closed::new();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("base.txt"), "not ours\n").unwrap();
    case.sql(&format!(
        "UPDATE sessions SET worktree_path = '{}' WHERE id = {{id}}",
        outside.path().display()
    ));
    assert_eq!(case.judge(), RetireOutcome::Kept("not_owned"));
    assert!(outside.path().join("base.txt").is_file());
    assert!(case.worktree.join("base.txt").is_file());

    // The path is a link now.
    let mut case = Closed::new();
    let moved = case.worktree.with_extension("moved");
    std::fs::rename(&case.worktree, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &case.worktree).unwrap();
    case.assert_kept("checkout_missing");

    // The running-gate records cannot be read.
    let mut case = Closed::new();
    let gates = crate::gates::running_dir(case.broker.main_root());
    if gates.exists() {
        std::fs::remove_dir_all(&gates).unwrap();
    }
    std::fs::create_dir_all(gates.parent().unwrap()).unwrap();
    std::fs::write(&gates, "in the way").unwrap();
    case.assert_kept("gates_unknown");

    // Git cannot say whose checkout this is.
    let mut case = Closed::new();
    std::fs::write(case.worktree.join(".git"), "not a pointer").unwrap();
    case.assert_kept("ownership_unknown");
}

#[test]
fn a_busy_claim_or_a_row_that_changes_before_the_move_keeps_the_checkout() {
    let mut case = Closed::new();
    let claim = case
        .broker
        .try_claim_worktree_lifecycle("test")
        .unwrap()
        .unwrap();
    case.assert_kept("lifecycle_busy");
    drop(claim);

    let database = case.broker.store_ref().db_path().to_path_buf();
    let id = case.session.id;
    super::super::super::retire::BEFORE_RETIRE_CLAIM.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move || {
            rusqlite::Connection::open(&database)
                .unwrap()
                .execute(
                    "UPDATE sessions SET cleanup_state = 'open', status = 'active' WHERE id = ?1",
                    [id],
                )
                .unwrap();
        }));
    });
    let outcome = case.judge();
    super::super::super::retire::BEFORE_RETIRE_CLAIM.with(|cell| *cell.borrow_mut() = None);
    assert_eq!(outcome, RetireOutcome::Kept("changed_session"));
    assert!(case.worktree.join("base.txt").is_file());
}

/// The second open-file observation, taken when the first is old, must be
/// complete: an incomplete one is not "nobody is using it".
#[test]
fn an_incomplete_second_observation_keeps_the_checkout() {
    let mut case = Closed::new();
    let mut run = case
        .broker
        .begin_checkout_retirement_run(Instant::now() + Duration::from_secs(600))
        .unwrap()
        .unwrap();
    run.process_use().unwrap();
    run.age_process_use_for_test(Duration::from_secs(600));
    super::super::super::retire::BEFORE_RETIRE_CLAIM.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(|| {
            crate::session_holder::set_process_use_snapshot_for_tests(Some(
                crate::reclaim::OpenFileSnapshot::Incomplete {
                    reason: "listing was cut short".into(),
                    observed: Vec::new(),
                },
            ));
        }));
    });
    let outcome = case
        .broker
        .retire_closed_checkout(case.session.id, &mut run)
        .unwrap();
    super::super::super::retire::BEFORE_RETIRE_CLAIM.with(|cell| *cell.borrow_mut() = None);
    assert_eq!(outcome, RetireOutcome::Kept("process_use_unknown"));
    assert!(case.worktree.join("base.txt").is_file());
}

/// Explicit cleanup, forced or not, keeps a checkout it cannot prove unused.
#[test]
fn cleanup_keeps_a_checkout_whose_commit_lane_or_artifact_state_is_unsafe() {
    let mut case = Closed::new();
    let lock =
        crate::file_lock::try_acquire_session_commit_lock(case.broker.main_root(), case.session.id)
            .unwrap();
    for force in [false, true] {
        let error = case.broker.cleanup(case.session.id, force).unwrap_err();
        assert!(
            error.to_string().contains("session-local commit lane"),
            "{error}"
        );
        assert!(case.worktree.join("base.txt").is_file());
    }
    drop(lock);

    let runtime = case.broker.main_root().join(".aethyme/run/artifact-use");
    if runtime.exists() {
        std::fs::remove_dir_all(&runtime).unwrap();
    }
    std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    std::fs::write(&runtime, "in the way").unwrap();
    for force in [false, true] {
        let error = case.broker.cleanup(case.session.id, force).unwrap_err();
        assert!(
            matches!(
                error,
                crate::BrokerOpError::CleanupArtifactUseRetained { id, .. } if id == case.session.id
            ),
            "{error}"
        );
        assert!(case.worktree.join("base.txt").is_file());
        assert!(!is_cleaned(&case.broker, case.session.id));
    }
}

/// An adopted checkout with unsaved work is refused without `--force`.
#[test]
fn cleanup_keeps_a_dirty_adopted_checkout() {
    let mut case = Closed::new();
    case.sql("UPDATE sessions SET origin = 'adopted' WHERE id = {id}");
    std::fs::write(case.worktree.join("unsaved.txt"), "work\n").unwrap();
    let error = case.broker.cleanup(case.session.id, false).unwrap_err();
    assert!(
        matches!(error, crate::BrokerOpError::DirtyWorktree { .. }),
        "{error}"
    );
    assert_eq!(
        std::fs::read_to_string(case.worktree.join("unsaved.txt")).unwrap(),
        "work\n"
    );
    assert!(!is_cleaned(&case.broker, case.session.id));
}

#[test]
fn an_open_session_inside_the_checkout_keeps_it() {
    let mut case = Closed::new();
    let nested = case.worktree.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    case.sql(&format!(
        "CREATE TEMP TABLE twin AS SELECT * FROM sessions WHERE id = {{id}}; \
         UPDATE twin SET id = id + 1000, branch = branch || '-twin', status = 'active', \
         cleanup_state = 'open', closed_at = NULL, worktree_path = '{}'; \
         INSERT INTO sessions SELECT * FROM twin",
        nested.display()
    ));
    case.assert_kept("open_session");
}

/// The same command removes an adopted checkout that holds nothing unsaved.
#[test]
fn cleanup_removes_a_clean_adopted_checkout() {
    let mut case = Closed::new();
    case.sql("UPDATE sessions SET origin = 'adopted' WHERE id = {id}");
    case.broker.cleanup(case.session.id, false).unwrap();
    assert!(!case.worktree.exists());
    assert!(is_cleaned(&case.broker, case.session.id));
}

/// Somebody else's `git worktree lock` is their protection: the checkout is
/// refused before anything of it is copied into a snapshot.
#[test]
fn a_locked_worktree_is_refused_before_a_snapshot_is_made() {
    let mut case = Closed::new();
    let root = case.broker.main_root().to_path_buf();
    let path = case.worktree.to_str().unwrap().to_owned();
    git_ok(&root, &["worktree", "unlock", &path]);
    git(
        &root,
        &["worktree", "lock", "--reason", "held elsewhere", &path],
    );
    let snapshot = format!("refs/aethyme/snapshots/{}", case.session.id);
    assert!(!git_ok(&root, &["rev-parse", "--verify", "-q", &snapshot]));

    case.assert_kept("worktree_locked");

    assert!(
        !git_ok(&root, &["rev-parse", "--verify", "-q", &snapshot]),
        "a snapshot was made of a locked worktree"
    );
    assert!(git(&root, &["worktree", "list", "--porcelain"]).contains("locked held elsewhere"));
    assert!(!is_cleaned(&case.broker, case.session.id));
}
