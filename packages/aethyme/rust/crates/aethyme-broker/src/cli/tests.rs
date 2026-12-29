use super::{UsageError, owned_comment_from_view};

#[test]
fn task_lease_classification_uses_normalized_actions_and_preserves_polling() {
    fn classify(public_args: &[&str]) -> super::TaskLeaseCommandClass {
        let public_args = public_args
            .iter()
            .map(|arg| (*arg).to_string())
            .collect::<Vec<_>>();
        let resolution = super::surface::resolve(&public_args);
        assert!(resolution.refusal.is_none(), "{public_args:?}");
        let subcommand = resolution.args.first().expect("resolved command");
        let parsed = super::parse(&resolution.args[1..]).expect("normalized command parses");
        super::task_lease_command_class(subcommand, &parsed)
    }

    use super::TaskLeaseCommandClass::{
        ClosedSessionAdministration, GuardedWork, NoSessionWork, ObservationOnly, OtherWork,
    };

    assert_eq!(
        classify(&["submit", "prepare", "status", "--session", "17"]),
        ObservationOnly,
        "the public alias normalizes to prepare status and does not renew or downgrade"
    );
    assert_eq!(
        classify(&[
            "advanced",
            "leases",
            "plan",
            "src/lib.rs",
            "--session",
            "17"
        ]),
        ObservationOnly
    );
    assert_eq!(classify(&["advanced", "leases"]), ObservationOnly);
    assert_eq!(
        classify(&["advanced", "note", "list", "--session", "17"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&[
            "advanced",
            "note",
            "send",
            "--session",
            "17",
            "--to-session",
            "18"
        ]),
        GuardedWork
    );
    assert_eq!(
        classify(&[
            "advanced",
            "note",
            "send",
            "--from",
            "automation:prebuild",
            "--to-session",
            "18"
        ]),
        NoSessionWork,
        "an automation note writes for the automation, not for the cwd session"
    );
    assert_eq!(
        classify(&["advanced", "ownership", "list"]),
        ObservationOnly
    );
    assert_eq!(classify(&["advanced", "hooks", "status"]), ObservationOnly);
    assert_eq!(
        classify(&["advanced", "review", "show", "--session", "17"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["advanced", "representation", "status", "--session", "17"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["advanced", "representation", "scan", "--session", "17"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["advanced", "operations", "list"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["advanced", "operations", "show", "42"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["advanced", "operations", "stats"]),
        ObservationOnly
    );
    assert_eq!(classify(&["advanced", "gates", "status"]), ObservationOnly);
    assert_eq!(
        classify(&["advanced", "gates", "manifest"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&[
            "advanced", "gates", "scope", "--base", "HEAD~1", "--head", "HEAD"
        ]),
        ObservationOnly
    );
    assert_eq!(classify(&["advanced", "events"]), ObservationOnly);
    assert_eq!(classify(&["advanced", "metrics"]), ObservationOnly);
    assert_eq!(classify(&["advanced", "insights"]), ObservationOnly);
    assert_eq!(
        classify(&["advanced", "handoff", "--session", "17"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["unblock"]),
        ObservationOnly,
        "the public no-id form resolves to the read-only blocker inventory"
    );
    assert_eq!(classify(&["unblock", "op:42"]), OtherWork);
    assert_eq!(
        classify(&["advanced", "exec-status", "--session", "17"]),
        ObservationOnly
    );
    assert_eq!(classify(&["advanced", "worktrees"]), ObservationOnly);
    assert_eq!(
        classify(&["advanced", "owners", "--commits", "a..b"]),
        ObservationOnly
    );
    assert_eq!(classify(&["advanced", "queue"]), ObservationOnly);
    assert_eq!(classify(&["advanced", "queue", "history"]), ObservationOnly);
    assert_eq!(classify(&["advanced", "report", "list"]), ObservationOnly);
    assert_eq!(
        classify(&["advanced", "report", "show", "captured.json"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&[
            "advanced",
            "report",
            "render",
            "captured.json",
            "--form",
            "form.yml"
        ]),
        ObservationOnly
    );
    assert_eq!(
        classify(&[
            "advanced",
            "report",
            "render",
            "captured.json",
            "--form",
            "form.yml",
            "--output",
            "captured.issue.md"
        ]),
        OtherWork
    );
    assert_eq!(
        classify(&[
            "advanced",
            "quality-report",
            "plan",
            "captured.json",
            "--repo",
            "acme/product",
            "--pr",
            "42"
        ]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["advanced", "deliveries", "list"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["advanced", "watch", "pr", "list"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["advanced", "watch", "repo", "events", "--id", "42"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&[
            "advanced",
            "watch",
            "pr",
            "monitoring",
            "status",
            "--session",
            "17"
        ]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["advanced", "external-events", "list"]),
        ObservationOnly
    );
    assert_eq!(classify(&["gc", "plan"]), ObservationOnly);
    assert_eq!(
        classify(&["advanced", "events", "prune", "--keep-days", "30"]),
        OtherWork
    );
    assert_eq!(
        classify(&["gc", "reclaim", "plan", "--session", "17"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&[
            "gc",
            "reclaim",
            "apply",
            "--confirm",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--session",
            "17"
        ]),
        OtherWork
    );
    assert_eq!(
        classify(&["finish", "cleanup", "42"]),
        ClosedSessionAdministration
    );
    assert_eq!(
        classify(&["finish", "cleanup", "resolve", "42", "--archive"]),
        ClosedSessionAdministration
    );
    assert_eq!(classify(&["finish", "cleanup", "audit"]), ObservationOnly);
    assert_eq!(
        classify(&["finish", "cleanup", "jj-workspaces"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["finish", "cleanup", "--all-cleaned"]),
        ObservationOnly
    );
    assert_eq!(
        classify(&["finish", "cleanup", "--all-cleaned", "--apply"]),
        ClosedSessionAdministration
    );
    assert_eq!(
        classify(&[
            "advanced",
            "leases",
            "claim",
            "src/lib.rs",
            "--session",
            "17"
        ]),
        GuardedWork
    );
    assert_eq!(
        classify(&[
            "advanced",
            "leases",
            "release",
            "src/lib.rs",
            "--session",
            "17"
        ]),
        GuardedWork
    );
    assert_eq!(
        classify(&["hooks", "pre-commit"]),
        OtherWork,
        "the raw-shell hook has no durable child witness and must drop finite expiry first"
    );
}

#[test]
fn reads_are_never_task_lease_work() {
    fn classify(public_args: &[&str]) -> super::TaskLeaseCommandClass {
        let resolution = super::surface::resolve(&strings(public_args));
        assert!(resolution.refusal.is_none(), "{public_args:?}");
        let subcommand = resolution.args.first().expect("resolved command");
        let parsed = super::parse(&resolution.args[1..]).expect("normalized command parses");
        super::task_lease_command_class(subcommand, &parsed)
    }
    use super::TaskLeaseCommandClass::{OtherWork, SessionRead};
    let reads: [&[&str]; 14] = [
        &["status", "--full", "--json"],
        &["status", "--refresh"],
        &["status", "readiness"],
        &["status", "doctor"],
        &["status", "doctor", "plan"],
        &["advanced", "agents"],
        &["advanced", "agents", "--json"],
        &["advanced", "resources", "list"],
        &["advanced", "resources", "pressure"],
        &["advanced", "resources", "plan", "request.json"],
        &["advanced", "console", "status"],
        &["advanced", "advisories", "list"],
        &["advanced", "exposures", "plan"],
        &["advanced", "trust", "status"],
    ];
    for args in reads {
        assert_eq!(classify(args), SessionRead, "{args:?}");
    }
    let writes: [&[&str]; 6] = [
        &["advanced", "resources", "release", "lease-1"],
        &["advanced", "resources", "reconcile"],
        &["advanced", "advisories", "ack", "a1"],
        &["advanced", "exposures", "apply"],
        &["advanced", "trust"],
        &["status", "doctor", "apply"],
    ];
    for args in writes {
        assert_eq!(classify(args), OtherWork, "{args:?}");
    }
}

#[test]
fn closed_session_admission_exceptions_are_narrowly_scoped() {
    fn reaches_handler(public_args: &[&str]) -> bool {
        let public_args = public_args
            .iter()
            .map(|arg| (*arg).to_string())
            .collect::<Vec<_>>();
        let resolution = super::surface::resolve(&public_args);
        assert!(resolution.refusal.is_none(), "{public_args:?}");
        let subcommand = resolution.args.first().expect("resolved command");
        let parsed = super::parse(&resolution.args[1..]).unwrap();
        super::closed_session_command_reaches_handler(subcommand, &parsed)
    }

    assert!(reaches_handler(&[
        "advanced",
        "leases",
        "claim",
        "src/lib.rs",
        "--session",
        "17"
    ]));
    assert!(reaches_handler(&[
        "advanced",
        "review",
        "request",
        "--session",
        "17"
    ]));
    assert!(reaches_handler(&[
        "advanced",
        "review",
        "unlock",
        "--session",
        "17"
    ]));
    assert!(reaches_handler(&[
        "advanced",
        "review",
        "reassign",
        "--session",
        "17",
        "--to-session",
        "18",
        "--reason",
        "handoff"
    ]));
    assert!(reaches_handler(&[
        "gc",
        "reclaim",
        "apply",
        "--confirm",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "--session",
        "17"
    ]));
    assert!(!reaches_handler(&[
        "advanced",
        "exec",
        "--session",
        "17",
        "--",
        "true"
    ]));
    assert!(!reaches_handler(&[
        "submit",
        "prepare",
        "run",
        "--session",
        "17"
    ]));
}

#[cfg(unix)]
#[test]
fn finish_can_be_retried_after_close_without_changing_finite_holder_binding() {
    const CHILD_SESSION_ENV: &str = "AETHYME_FINISH_CLOSED_SESSION_TEST_SESSION";
    const CHILD_EXPECT_CLOSED_ENV: &str = "AETHYME_FINISH_CLOSED_SESSION_TEST_EXPECT_CLOSED";
    if let Ok(session_id) = std::env::var(CHILD_SESSION_ENV) {
        let args = vec![
            "finish".to_owned(),
            "--session".to_owned(),
            session_id,
            "--keep-worktree".to_owned(),
            "--json".to_owned(),
        ];
        let result = super::run_inner(&args, &super::CompatibilityMode::Normal);
        if std::env::var(CHILD_EXPECT_CLOSED_ENV).as_deref() == Ok("true") {
            result.expect("a repeat finish should inspect the closed row and report its state");
        } else {
            match result {
                Err(super::UsageError::Exit { message, code })
                    if code == crate::exit_status::REFUSED
                        && message.contains("held by another live agent process") => {}
                other => panic!("open finish must retain foreign-holder refusal: {other:?}"),
            }
        }
        return;
    }

    let repository = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(repository.path())
            .env("GIT_AUTHOR_NAME", "closed finish test")
            .env("GIT_AUTHOR_EMAIL", "closed-finish@example.invalid")
            .env("GIT_COMMITTER_NAME", "closed finish test")
            .env("GIT_COMMITTER_EMAIL", "closed-finish@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repository.path().join("tracked.txt"), "fixture\n").unwrap();
    git(&["add", "tracked.txt"]);
    git(&["commit", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repository.path()).unwrap();
    let session = broker
        .start_worktree("closed finish fixture", None)
        .unwrap();

    struct OwnedChild(std::process::Child);
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            match self.0.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => {}
                Err(error) => eprintln!("cannot inspect holder fixture process: {error}"),
            }
            if let Err(error) = self.0.kill() {
                eprintln!("holder fixture cleanup: {error}");
            }
            if let Err(error) = self.0.wait() {
                eprintln!("holder fixture wait: {error}");
            }
        }
    }
    let holder_process = OwnedChild(
        std::process::Command::new("/bin/sleep")
            .arg("60")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start the owned sibling holder process"),
    );
    let holder_pid = i64::from(holder_process.0.id());
    let process_table = crate::session_holder::ProcessTable::snapshot()
        .expect("the parent process table is readable");
    let holder = process_table
        .process(holder_pid)
        .expect("the owned sibling appears in its process table");
    let parent_pid = std::process::id() as i64;
    assert_ne!(holder.pid, parent_pid);
    assert!(
        process_table.process(parent_pid).is_some(),
        "the spawned CLI caller override must resolve to this live parent"
    );
    broker
        .store()
        .append_event(
            crate::events::SESSION_HOLDER_BOUND,
            Some(session.id),
            Some(&crate::events::session_holder_task_lease_bound_payload(
                &holder,
                "task_lease_enabled",
                None,
            )),
        )
        .unwrap();
    let before_event_id = broker
        .store()
        .latest_session_holder_event(session.id)
        .unwrap()
        .unwrap()
        .id;
    let db_path = broker.store().db_path().to_path_buf();

    let run_finish_child = |broker: &crate::Broker, expect_closed: bool| {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .arg("finish_can_be_retried_after_close_without_changing_finite_holder_binding")
            .arg("--nocapture")
            .current_dir(repository.path())
            .env(CHILD_SESSION_ENV, session.id.to_string())
            .env(CHILD_EXPECT_CLOSED_ENV, expect_closed.to_string());
        broker
            .configure_storage_context_for_child(&mut child)
            .expect("bind the child CLI to fixture-owned storage");
        child.env(
            crate::session_holder::AGENT_PID_ENV,
            std::process::id().to_string(),
        );
        child.output().unwrap()
    };

    let open_finish = run_finish_child(&broker, false);
    assert!(
        open_finish.status.success(),
        "open-finish child test failed: stdout={} stderr={}",
        String::from_utf8_lossy(&open_finish.stdout),
        String::from_utf8_lossy(&open_finish.stderr)
    );
    assert!(
        !broker
            .store()
            .session(session.id)
            .unwrap()
            .status
            .is_closed(),
        "an open session with a foreign holder must remain open"
    );

    broker.close(session.id).unwrap();
    let closed_finish = run_finish_child(&broker, true);
    assert!(
        closed_finish.status.success(),
        "closed-finish child test failed: stdout={} stderr={}",
        String::from_utf8_lossy(&closed_finish.stdout),
        String::from_utf8_lossy(&closed_finish.stderr)
    );
    drop(broker);

    let conn = rusqlite::Connection::open(db_path).unwrap();
    let after_event_id: i64 = conn
        .query_row(
            "SELECT MAX(id) FROM events WHERE session_id = ?1 AND kind = 'session.holder_bound'",
            [session.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        after_event_id, before_event_id,
        "a repeat finish on a closed session must not heartbeat or downgrade its holder"
    );
}

/// A read from someone other than the finite task lease's holder used to be
/// refused ("not covered by its child-lifetime protocol"), which agents read
/// as being blocked. It must succeed and leave the holder binding untouched.
#[cfg(unix)]
#[test]
fn a_read_from_a_non_holder_of_a_finite_task_lease_succeeds() {
    const CHILD_ENV: &str = "AETHYME_TASK_LEASE_READ_TEST_CHILD";
    if std::env::var(CHILD_ENV).is_ok() {
        let args = vec!["agents".to_owned(), "--json".to_owned()];
        if let Err(error) = super::run_inner(&args, &super::CompatibilityMode::Normal) {
            panic!("a read from a non-holder must not be refused: {error:?}");
        }
        return;
    }

    let repository = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(repository.path())
            .env("GIT_AUTHOR_NAME", "task lease read test")
            .env("GIT_AUTHOR_EMAIL", "task-lease-read@example.invalid")
            .env("GIT_COMMITTER_NAME", "task lease read test")
            .env("GIT_COMMITTER_EMAIL", "task-lease-read@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repository.path().join("tracked.txt"), "fixture\n").unwrap();
    git(&["add", "tracked.txt"]);
    git(&["commit", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repository.path()).unwrap();
    let session = broker
        .start_worktree("task lease read fixture", None)
        .unwrap();

    struct OwnedChild(std::process::Child);
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            if let Err(error) = self.0.kill() {
                eprintln!("holder fixture cleanup: {error}");
            }
            if let Err(error) = self.0.wait() {
                eprintln!("holder fixture wait: {error}");
            }
        }
    }
    let holder_process = OwnedChild(
        std::process::Command::new("/bin/sleep")
            .arg("60")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start the owned sibling holder process"),
    );
    let holder_pid = i64::from(holder_process.0.id());
    let process_table = crate::session_holder::ProcessTable::snapshot()
        .expect("the parent process table is readable");
    let holder = process_table
        .process(holder_pid)
        .expect("the owned sibling appears in its process table");
    broker
        .store()
        .append_event(
            crate::events::SESSION_HOLDER_BOUND,
            Some(session.id),
            Some(&crate::events::session_holder_task_lease_bound_payload(
                &holder,
                "task_lease_enabled",
                None,
            )),
        )
        .unwrap();
    let before_event_id = broker
        .store()
        .latest_session_holder_event(session.id)
        .unwrap()
        .unwrap()
        .id;

    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .arg("a_read_from_a_non_holder_of_a_finite_task_lease_succeeds")
        .arg("--nocapture")
        .current_dir(&session.worktree_path)
        .env(CHILD_ENV, "1");
    broker
        .configure_storage_context_for_child(&mut child)
        .expect("bind the child CLI to fixture-owned storage");
    child.env(
        crate::session_holder::AGENT_PID_ENV,
        std::process::id().to_string(),
    );
    let output = child.output().unwrap();
    assert!(
        output.status.success(),
        "non-holder read child failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let after_event_id = broker
        .store()
        .latest_session_holder_event(session.id)
        .unwrap()
        .unwrap()
        .id;
    assert_eq!(
        after_event_id, before_event_id,
        "a read must neither renew nor downgrade the holder's finite task lease"
    );
}

#[cfg(unix)]
#[test]
fn session_operation_guard_is_acquired_before_startup_maintenance() {
    const CHILD_SESSION_ENV: &str = "AETHYME_SESSION_GUARD_STARTUP_TEST_SESSION";
    if let Ok(session_id) = std::env::var(CHILD_SESSION_ENV) {
        let args = vec![
            "heartbeat".to_owned(),
            "--session".to_owned(),
            session_id.clone(),
        ];
        let result = super::run_inner(&args, &super::CompatibilityMode::Normal);
        let Err(UsageError::Message(message)) = result else {
            panic!("the startup shared-lock refusal must precede broker open");
        };
        assert!(message.contains(&format!("session {session_id} is being retired")));
        return;
    }

    let repository = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(repository.path())
            .env("GIT_AUTHOR_NAME", "startup guard test")
            .env("GIT_AUTHOR_EMAIL", "startup-guard@example.invalid")
            .env("GIT_COMMITTER_NAME", "startup guard test")
            .env("GIT_COMMITTER_EMAIL", "startup-guard@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repository.path().join("tracked.txt"), "fixture\n").unwrap();
    git(&["add", "tracked.txt"]);
    git(&["commit", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repository.path()).unwrap();
    let session = broker
        .start_worktree("startup guard fixture", None)
        .unwrap();
    let parent = crate::session_holder::ProcessTable::snapshot()
        .expect("the parent process table is readable")
        .process(std::process::id() as i64)
        .expect("the test process appears in its process table");
    broker
        .store()
        .append_event(
            crate::events::SESSION_HOLDER_BOUND,
            Some(session.id),
            Some(&crate::events::session_holder_bound_payload(
                &parent,
                "registered",
                None,
            )),
        )
        .unwrap();
    let before_event_id = broker
        .store()
        .latest_session_holder_event(session.id)
        .unwrap()
        .unwrap()
        .id;
    let before_activity = broker.store().session(session.id).unwrap().last_activity_at;
    let db_path = broker.store().db_path().to_path_buf();

    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .arg("session_operation_guard_is_acquired_before_startup_maintenance")
        .arg("--nocapture")
        .current_dir(repository.path())
        .env(CHILD_SESSION_ENV, session.id.to_string())
        .env(crate::session_holder::AGENT_PID_ENV, parent.pid.to_string());
    broker
        .configure_storage_context_for_child(&mut child)
        .expect("bind the child CLI to fixture-owned storage");
    drop(broker);

    let retirement_guard = crate::file_lock::try_acquire_session_operation_guard(
        repository.path(),
        session.id,
        crate::file_lock::SessionOperationLockMode::Exclusive,
    )
    .unwrap()
    .expect("simulated retirement owns the exclusive startup fence");
    let output = child.output().unwrap();
    drop(retirement_guard);
    assert!(
        output.status.success(),
        "child test failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let conn = rusqlite::Connection::open(db_path).unwrap();
    let (activity_after, event_after): (i64, i64) = conn
        .query_row(
            "SELECT s.last_activity_at,
                    (SELECT MAX(id) FROM events WHERE session_id = s.id
                     AND kind = 'session.holder_bound')
             FROM sessions s WHERE s.id = ?1",
            [session.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(activity_after, before_activity);
    assert_eq!(event_after, before_event_id);
}

#[test]
fn exec_timeout_is_parsed_separately_from_child_arguments() {
    let args = [
        "--session",
        "42",
        "--timeout",
        "17",
        "--",
        "tool",
        "--timeout",
        "child-value",
    ]
    .into_iter()
    .map(str::to_string)
    .collect::<Vec<_>>();
    let parsed = super::parse(&args).unwrap();

    assert_eq!(parsed.session, Some(42));
    assert_eq!(parsed.timeout_seconds, Some(17));
    assert_eq!(
        parsed.exec_command,
        vec!["tool", "--timeout", "child-value"]
    );
    super::validate_flags("exec", &parsed).unwrap();
}

#[test]
fn session_commit_parses_its_flags_before_git_arguments() {
    let args = [
        "--session",
        "42",
        "--non-interactive",
        "--timeout",
        "17",
        "--json",
        "--",
        "-m",
        "commit message",
    ]
    .into_iter()
    .map(str::to_string)
    .collect::<Vec<_>>();
    let parsed = super::parse(&args).unwrap();

    assert_eq!(parsed.session, Some(42));
    assert!(parsed.non_interactive);
    assert_eq!(parsed.timeout_seconds, Some(17));
    assert!(parsed.json);
    assert_eq!(parsed.exec_command, vec!["-m", "commit message"]);
    super::validate_flags("commit", &parsed).unwrap();
}

/// One entry of `gh pr view --json comments`. `id` is spelled the way `gh`
/// really spells it -- a GraphQL node id -- so a test can never accidentally
/// pass by reading the field the edit endpoint cannot use.
fn gh_comment(url: &str, body: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "IC_kwDOQ07FcM8AAAABUHRMPQ",
        "url": url,
        "body": body,
    })
}

/// A body carrying the marker the projection recognises as its own.
fn ours(body: &str) -> String {
    format!("{}\n{body}", crate::COMMENT_MARKER)
}

// `UsageError` derives no `Debug` -- it cannot implement `Display` either,
// because the blanket `From<E: Display>` above would then collide with
// core's reflexive `From<T> for T` -- so these match rather than `expect`.

#[test]
fn an_aethyme_comment_is_found_by_the_rest_id_in_its_url() {
    let comments = [
        gh_comment("https://github.com/o/r/pull/9#issuecomment-11", "hello"),
        gh_comment(
            "https://github.com/o/r/pull/9#issuecomment-5644766269",
            &ours("body"),
        ),
    ];
    let Ok(Some(owned)) = owned_comment_from_view("o/r", 9, &comments) else {
        panic!("a readable url on our own comment is the ordinary case");
    };
    assert_eq!(owned.id, 5_644_766_269);
}

/// Issue #178's shape once more: a marker with an unreadable id is the one
/// place where refusing beats guessing, because guessing posts a second
/// comment beside the first and does it again every sweep, forever.
#[test]
fn an_unreadable_url_on_our_own_comment_is_refused_not_dropped() {
    let comments = [gh_comment("https://github.com/o/r/pull/9", &ours("body"))];
    let Err(UsageError::Message(message)) = owned_comment_from_view("o/r", 9, &comments) else {
        panic!("our own comment with no recoverable id must refuse");
    };
    assert!(message.contains("o/r#9"), "{message}");
    assert!(message.contains("refusing to project"), "{message}");
}

/// Someone else's comment was never a candidate, so an unreadable url on it
/// costs nothing -- refusing there would stall the projection on a stranger.
#[test]
fn an_unreadable_url_on_a_foreign_comment_is_skipped() {
    let comments = [
        gh_comment("https://github.com/o/r/pull/9", "drive-by"),
        gh_comment(
            "https://github.com/o/r/pull/9#issuecomment-12",
            &ours("body"),
        ),
    ];
    let Ok(Some(owned)) = owned_comment_from_view("o/r", 9, &comments) else {
        panic!("a stranger's unreadable url is not our problem");
    };
    assert_eq!(owned.id, 12);
}

#[test]
fn a_pull_request_aethyme_has_never_commented_on_owns_nothing() {
    let comments = [gh_comment(
        "https://github.com/o/r/pull/9#issuecomment-11",
        "hello",
    )];
    assert!(matches!(
        owned_comment_from_view("o/r", 9, &comments),
        Ok(None)
    ));
}

fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_string()).collect()
}

#[test]
fn status_queue_projection_separates_current_from_terminal_states() {
    for status in [
        crate::MergeStatus::Submitted,
        crate::MergeStatus::Simulating,
        crate::MergeStatus::Conflict,
        crate::MergeStatus::Verified,
    ] {
        assert!(super::queue_status_is_current(status));
    }
    for status in [
        crate::MergeStatus::Promoted,
        crate::MergeStatus::ExternallyLanded,
        crate::MergeStatus::Rejected,
        crate::MergeStatus::Superseded,
    ] {
        assert!(!super::queue_status_is_current(status));
    }
}

#[test]
fn telemetry_classification_tracks_semantic_mutability() {
    for command in [
        args(&["status"]),
        args(&["status", "--summary", "--json"]),
        args(&["status", "--compact", "--json-output"]),
        args(&["status", "--json"]),
        args(&["status", "--session", "7", "--json"]),
        args(&["certify"]),
        args(&["readiness", "--require", "agent-ready"]),
        args(&["hooks", "status"]),
        args(&["leases", "plan", "src/lib.rs"]),
        args(&["queue"]),
        args(&["events"]),
        args(&["events", "--follow"]),
        args(&["metrics"]),
        args(&["handoff", "--session", "7"]),
        args(&["handoff", "--worktree", "."]),
        args(&["report", "capture"]),
        args(&["report", "list"]),
        args(&["report", "show", "report.json"]),
        args(&["report", "render", "report.json"]),
        args(&["checkpoint", "plan", "--session", "7"]),
        args(&["gates", "validate"]),
        args(&["gates", "semantic", "--session", "7"]),
        args(&["gates", "doctor"]),
        args(&["doctor"]),
        args(&["gc", "plan"]),
        args(&["storage"]),
        args(&["storage", "plan"]),
        args(&[
            "storage",
            "identity",
            "plan",
            "/state/host.db",
            "/worktrees/repo",
        ]),
        args(&["operations"]),
        args(&["operations", "stats"]),
        args(&["advisories", "list"]),
        args(&["advisories", "show", "1"]),
        args(&["external-events", "list"]),
        args(&["external-events", "show", "1"]),
        args(&["review", "show", "--session", "7"]),
        args(&["git", "--session", "7", "--", "status"]),
        args(&[
            "gh",
            "--session",
            "7",
            "--repo",
            "o/r",
            "--",
            "pr",
            "view",
            "1",
        ]),
    ] {
        assert!(
            !super::command_records_metric(&command),
            "read-only reporter should not record telemetry: {command:?}"
        );
    }

    for command in [
        args(&["gates", "affected", "--session", "7"]),
        args(&["hooks", "install"]),
        args(&["events", "prune", "--keep-days", "7"]),
        args(&["gates", "run", "--session", "7"]),
        args(&["gates", "doctor", "--probe"]),
        args(&["doctor", "--fix-version"]),
        args(&["gc", "apply", "--confirm", "digest"]),
        args(&["storage", "apply", "--confirm", "digest"]),
        args(&[
            "storage",
            "identity",
            "apply",
            "/state/host.db",
            "/worktrees/repo",
            "--confirm",
            "old:new",
        ]),
        args(&["report", "file", "reviewed.issue.md"]),
        args(&[
            "checkpoint",
            "apply",
            "--session",
            "7",
            "--confirm",
            "digest",
        ]),
        args(&["status", "--full", "--json"]),
        args(&["status", "--refresh"]),
        args(&["agents"]),
        args(&["leases"]),
        args(&["operations", "reconcile", "--operation", "1"]),
        args(&["advisories", "ack", "1"]),
        args(&["advisories", "suppress", "1"]),
        args(&["external-events", "ingest", "event.json"]),
        args(&[
            "external-events",
            "reconcile",
            "1",
            "--outcome",
            "ignore",
            "--reason",
            "not-applicable",
        ]),
        args(&[
            "review",
            "register",
            "--session",
            "7",
            "--repo",
            "o/r",
            "--pr",
            "1",
        ]),
        args(&["review", "request", "--session", "7"]),
        args(&["review", "unlock", "--session", "7"]),
        args(&["git", "--session", "7", "--", "push"]),
        args(&[
            "gh",
            "--session",
            "7",
            "--repo",
            "o/r",
            "--",
            "pr",
            "merge",
            "1",
        ]),
    ] {
        assert!(
            super::command_records_metric(&command),
            "stateful command should record telemetry: {command:?}"
        );
    }
}

#[test]
fn parse_accepts_readiness_requirement() {
    let args = ["--require".into(), "parallel-ready".into(), "--json".into()];
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("readiness flags should parse"),
    };
    assert_eq!(parsed.required_mode.as_deref(), Some("parallel-ready"));
    assert!(parsed.json);
}

#[test]
fn parse_accepts_explicit_pull_request_review_target() {
    let parsed = super::parse(&args(&[
        "start",
        "--task",
        "review workspace",
        "--pull-request",
        "42",
    ]))
    .unwrap_or_else(|_| panic!("explicit pull-request target should parse"));

    assert_eq!(parsed.pull_request, Some(42));
}

#[test]
fn parse_accepts_chau7_session_identity_flags() {
    let parsed = super::parse(&args(&[
        "start-agent",
        "--task",
        "review workspace",
        "--cmd",
        "claude --continue",
        "--repo-name",
        "Aethyme",
        "--tab-name",
        "Fix auth",
        "--short-name",
        "Fix auth",
        "--ai-provider",
        "claude",
    ]))
    .unwrap_or_else(|_| panic!("Chau7 session identity flags should parse"));

    assert_eq!(parsed.repo_name.as_deref(), Some("Aethyme"));
    assert_eq!(parsed.tab_name.as_deref(), Some("Fix auth"));
    assert_eq!(parsed.ai_provider.as_deref(), Some("claude"));
    assert_eq!(
        super::session_context(&parsed)
            .unwrap_or_else(|_| panic!("short-name context should validate")),
        crate::SessionContext::new(
            Some("Aethyme".into()),
            Some("Fix auth".into()),
            Some("claude".into())
        )
        .with_short_name(Some("Fix auth".into()))
    );
}

/// Callers written before short names existed must keep working: a missing
/// `--short-name` names a new session after its task.
#[test]
fn a_missing_short_name_is_derived_from_the_task() {
    let parsed = super::parse(&args(&["start", "--task", "Fix auth token refresh"]))
        .unwrap_or_else(|_| panic!("start without --short-name should parse"));
    assert_eq!(
        super::session_context(&parsed)
            .unwrap_or_else(|_| panic!("a missing short name must not be an error"))
            .short_name
            .as_deref(),
        Some("Fix auth token refresh")
    );
}

/// `--reuse` without a name passes none, so the store keeps the stored name
/// instead of replacing it with one derived from the follow-up task.
#[test]
fn reuse_without_a_short_name_keeps_the_stored_one() {
    let parsed = super::parse(&args(&["start", "--reuse", "--task", "follow-up"]))
        .unwrap_or_else(|_| panic!("reuse should parse"));
    assert_eq!(
        super::session_context(&parsed)
            .unwrap_or_else(|_| panic!("reuse without a short name must not be an error"))
            .short_name,
        None
    );
}

#[test]
fn derived_short_names_fit_the_limit_at_a_word_boundary() {
    let long = "Implement broker short names and Chau7 tab renaming for sessions";
    let derived = crate::derive_session_short_name(long)
        .unwrap_or_else(|| panic!("a long task still yields a name"));
    assert_eq!(derived, "Implement broker short names and Chau7 tab");
    assert!(derived.chars().count() <= crate::MAX_SESSION_SHORT_NAME_CHARS);
    assert!(crate::validate_session_short_name(&derived).is_ok());

    let one_word = "x".repeat(60);
    assert_eq!(
        crate::derive_session_short_name(&one_word).map(|name| name.chars().count()),
        Some(crate::MAX_SESSION_SHORT_NAME_CHARS)
    );
    assert_eq!(crate::derive_session_short_name(" \n\t\u{7f} "), None);
}

#[test]
fn session_creation_context_validates_an_explicit_short_name() {
    let too_long = "x".repeat(49);
    for invalid in ["   ", "line\nbreak", "a\u{7f}b", too_long.as_str()] {
        let parsed = super::parse(&args(&[
            "start",
            "--task",
            "implementation",
            "--short-name",
            invalid,
        ]))
        .unwrap_or_else(|_| panic!("short-name option should parse"));
        assert!(super::session_context(&parsed).is_err(), "{invalid:?}");
    }

    let parsed = super::parse(&args(&[
        "start",
        "--task",
        "implementation",
        "--short-name",
        "  compact label  ",
    ]))
    .unwrap_or_else(|_| panic!("short-name option should parse"));
    assert_eq!(
        super::session_context(&parsed)
            .unwrap_or_else(|_| panic!("valid short name should be accepted"))
            .short_name
            .as_deref(),
        Some("compact label")
    );
}

#[test]
fn parse_accepts_read_only_exact_gate_scope_evaluation() {
    let parsed = match super::parse(&args(&[
        "gates",
        "scope",
        "--base",
        "refs/heads/main",
        "--head",
        "feature",
        "--json",
    ])) {
        Ok(parsed) => parsed,
        Err(_) => panic!("exact gate scope should parse"),
    };
    assert_eq!(parsed.positional, vec!["gates", "scope"]);
    assert_eq!(parsed.base.as_deref(), Some("refs/heads/main"));
    assert_eq!(parsed.head.as_deref(), Some("feature"));
    assert!(parsed.json);
    assert!(!super::command_records_metric(&args(&[
        "gates", "scope", "--base", "main", "--head", "feature"
    ])));
    assert!(!super::command_records_metric(&args(&[
        "gates", "manifest", "--head", "feature"
    ])));
}

#[test]
fn parse_accepts_explicit_gate_doctor_probe() {
    let parsed = match super::parse(&args(&[
        "doctor",
        "--probe",
        "--only",
        "integration",
        "--json",
    ])) {
        Ok(parsed) => parsed,
        Err(_) => panic!("gate doctor probe flags should parse"),
    };
    assert_eq!(parsed.positional, vec!["doctor"]);
    assert!(parsed.probe);
    assert_eq!(parsed.only.as_deref(), Some("integration"));
    assert!(parsed.json);
}

#[test]
fn parse_accepts_gc_plan_and_confirmed_apply() {
    let Ok(plan) = super::parse(&args(&["plan", "--json"])) else {
        panic!("gc plan should parse");
    };
    assert_eq!(plan.positional, vec!["plan"]);
    assert!(plan.json);

    let Ok(full_plan) = super::parse(&args(&["plan", "--full-scan", "--json"])) else {
        panic!("explicit full gc plan should parse");
    };
    assert!(full_plan.full_scan);

    let Ok(apply) = super::parse(&args(&["apply", "--confirm", "aabb"])) else {
        panic!("gc apply should parse");
    };
    assert_eq!(apply.positional, vec!["apply"]);
    assert_eq!(apply.confirm.as_deref(), Some("aabb"));

    let Ok(full_apply) = super::parse(&args(&["apply", "--confirm", "aabb", "--full-scan"])) else {
        panic!("gc apply with the plan scan mode should parse");
    };
    assert!(full_apply.full_scan);

    let Ok(abandon) = super::parse(&args(&["abandon", "--confirm", "aabb"])) else {
        panic!("gc abandon should parse");
    };
    assert_eq!(abandon.positional, vec!["abandon"]);
    assert_eq!(abandon.confirm.as_deref(), Some("aabb"));

    let Ok(forget) = super::parse(&args(&["forget-abandoned", "--confirm", "aabb"])) else {
        panic!("gc forget-abandoned should parse");
    };
    assert_eq!(forget.positional, vec!["forget-abandoned"]);
    assert_eq!(forget.confirm.as_deref(), Some("aabb"));
}

#[test]
fn parse_accepts_exact_session_artifact_use_reconciliation() {
    let plan = super::parse(&args(&[
        "artifact-use",
        "reconcile",
        "plan",
        "2469",
        "--json",
    ]))
    .unwrap_or_else(|_| panic!("artifact-use reconciliation plan should parse"));
    assert_eq!(
        plan.positional,
        vec!["artifact-use", "reconcile", "plan", "2469"]
    );
    assert!(plan.json);
    super::validate_flags("gc", &plan).unwrap();

    let apply = super::parse(&args(&[
        "artifact-use",
        "reconcile",
        "apply",
        "2470",
        "--confirm",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ]))
    .unwrap_or_else(|_| panic!("artifact-use reconciliation apply should parse"));
    assert_eq!(
        apply.positional,
        vec!["artifact-use", "reconcile", "apply", "2470"]
    );
    super::validate_flags("gc", &apply).unwrap();
    assert_eq!(
        apply.confirm.as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
}

#[test]
fn parse_accepts_checkpoint_recovery_confirmation() {
    let parsed = super::parse(&args(&[
        "checkpoint",
        "apply",
        "--session",
        "7",
        "--confirm",
        "aabb",
        "--json",
    ]))
    .unwrap_or_else(|_| panic!("checkpoint recovery should parse"));
    assert_eq!(parsed.positional, vec!["checkpoint", "apply"]);
    assert_eq!(parsed.session, Some(7));
    assert_eq!(parsed.confirm.as_deref(), Some("aabb"));
    assert!(parsed.json);
}

#[test]
fn parse_accepts_read_only_lease_plan_with_multiple_paths() {
    let parsed = match super::parse(&args(&[
        "leases",
        "plan",
        "src/lib.rs",
        "docs/",
        "--session",
        "7",
        "--json",
    ])) {
        Ok(parsed) => parsed,
        Err(_) => panic!("lease plan should parse"),
    };
    assert_eq!(
        parsed.positional,
        vec!["leases", "plan", "src/lib.rs", "docs/"]
    );
    assert_eq!(parsed.session, Some(7));
    assert!(parsed.json);
    assert!(!super::command_records_metric(&args(&[
        "leases",
        "plan",
        "src/lib.rs"
    ])));
}

#[test]
fn parse_accepts_repeated_planned_session_paths() {
    let parsed = match super::parse(&args(&[
        "--task",
        "rewrite policies",
        "--path",
        "generated/",
        "--path",
        "AGENTS.md",
        "--json",
    ])) {
        Ok(parsed) => parsed,
        Err(_) => panic!("planned paths should parse"),
    };
    assert_eq!(
        parsed.planned_paths,
        vec!["generated/".to_string(), "AGENTS.md".to_string()]
    );
    assert!(parsed.json);
}

#[test]
fn parse_accepts_read_only_handoff_selectors() {
    let by_session = match super::parse(&args(&["handoff", "--session", "7", "--json"])) {
        Ok(parsed) => parsed,
        Err(_) => panic!("session handoff should parse"),
    };
    assert_eq!(by_session.session, Some(7));
    assert!(by_session.worktree.is_none());
    assert!(by_session.json);

    let by_worktree =
        match super::parse(&args(&["handoff", "--worktree", ".aethyme/worktrees/task"])) {
            Ok(parsed) => parsed,
            Err(_) => panic!("worktree handoff should parse"),
        };
    assert!(by_worktree.session.is_none());
    assert_eq!(
        by_worktree.worktree.as_deref(),
        Some(std::path::Path::new(".aethyme/worktrees/task"))
    );
    assert!(!super::command_records_metric(&args(&[
        "handoff",
        "--session",
        "7",
    ])));
}

#[test]
fn parse_accepts_offline_report_capture_outputs() {
    let parsed = match super::parse(&args(&[
        "capture",
        "--kind",
        "bug",
        "--title",
        "Gate failed",
        "--session",
        "7",
        "--include-task",
        "--output",
        "reviewed.json",
    ])) {
        Ok(parsed) => parsed,
        Err(_) => panic!("report capture should parse"),
    };
    assert_eq!(parsed.positional, vec!["capture"]);
    assert_eq!(parsed.kind.as_deref(), Some("bug"));
    assert_eq!(parsed.title.as_deref(), Some("Gate failed"));
    assert_eq!(parsed.session, Some(7));
    assert!(parsed.include_task);
    assert_eq!(
        parsed.output.as_deref(),
        Some(std::path::Path::new("reviewed.json"))
    );
    assert!(!super::command_records_metric(&args(&[
        "report",
        "capture",
        "--kind",
        "bug",
        "--title",
        "Gate failed",
    ])));
}

#[test]
fn parse_accepts_explicit_doctor_version_fix() {
    let args = vec!["doctor".to_string(), "--fix-version".to_string()];
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("doctor --fix-version should parse"),
    };

    assert_eq!(parsed.positional, vec!["doctor"]);
    assert!(parsed.fix_version);
}

#[test]
fn parse_accepts_quick_test_with_gate() {
    let args = vec!["quick-test".to_string(), "--with-gate".to_string()];
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("quick-test --with-gate should parse"),
    };

    assert_eq!(parsed.positional, vec!["quick-test"]);
    assert!(parsed.with_gate);
}

#[test]
fn parse_accepts_integration_reconcile_options() {
    let args = vec![
        "integration".to_string(),
        "reconcile".to_string(),
        "--upstream".to_string(),
        "origin/main".to_string(),
        "--resolution-file".to_string(),
        "reconciliation.json".to_string(),
        "--write-resolution-template".to_string(),
        "reconciliation-template.json".to_string(),
        "--apply".to_string(),
        "--confirm".to_string(),
        "a".repeat(64),
    ];
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("integration reconcile options should parse"),
    };

    assert_eq!(parsed.upstream.as_deref(), Some("origin/main"));
    assert_eq!(
        parsed.resolution_file.as_deref(),
        Some(std::path::Path::new("reconciliation.json"))
    );
    assert_eq!(
        parsed.write_resolution_template.as_deref(),
        Some(std::path::Path::new("reconciliation-template.json"))
    );
    assert!(parsed.apply);
    assert_eq!(parsed.confirm, Some("a".repeat(64)));
}

#[test]
fn resolution_template_write_is_atomic_and_never_clobbers() {
    let tmp = tempfile::tempdir().unwrap();
    let output = tmp.path().join("resolution.json");
    let document = crate::IntegrationReconcileResolutionTemplateDocument {
        schema_version: 2,
        upstream_ref: "origin/main".into(),
        upstream_commit: "a".repeat(40),
        old_integration: "b".repeat(40),
        operator: None,
        resolutions: Vec::new(),
        unrecorded_resolutions: Vec::new(),
    };

    assert!(super::write_reconciliation_resolution_template(&output, &document).is_ok());
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(value["schema_version"], 2);
    assert!(value["operator"].is_null());
    let error = match super::write_reconciliation_resolution_template(&output, &document) {
        Err(super::UsageError::Message(error)) => error,
        _ => panic!("second write should return a no-clobber usage error"),
    };
    assert!(error.contains("refusing to overwrite"), "{error}");
}

#[test]
fn parse_accepts_guarded_exec_command_after_separator() {
    let args = vec![
        "exec".to_string(),
        "--session".to_string(),
        "7".to_string(),
        "--non-interactive".to_string(),
        "--".to_string(),
        "cargo".to_string(),
        "fmt".to_string(),
        "--check".to_string(),
    ];
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("exec with -- separator should parse"),
    };

    assert_eq!(parsed.positional, vec!["exec"]);
    assert_eq!(parsed.session, Some(7));
    assert!(parsed.non_interactive);
    assert_eq!(parsed.exec_command, vec!["cargo", "fmt", "--check"]);
}

#[test]
fn non_interactive_exec_flag_is_broker_side_and_exec_only() {
    let after_separator = super::parse(&strings(&[
        "exec",
        "--session",
        "7",
        "--",
        "--non-interactive",
    ]))
    .unwrap_or_else(|_| panic!("child arguments should parse"));
    assert!(!after_separator.non_interactive);
    assert_eq!(after_separator.exec_command, vec!["--non-interactive"]);

    let exec = super::parse(&strings(&[
        "exec",
        "--session",
        "7",
        "--non-interactive",
        "--",
        "true",
    ]))
    .unwrap_or_else(|_| panic!("guarded exec option should parse"));
    assert!(super::validate_flags("exec", &exec).is_ok());

    let git = super::parse(&strings(&[
        "git",
        "--session",
        "7",
        "--non-interactive",
        "--",
        "git",
        "status",
    ]))
    .unwrap_or_else(|_| panic!("the shared parser recognizes broker flags"));
    assert!(super::validate_flags("git", &git).is_err());
}

#[test]
fn parse_accepts_coordinated_github_operation() {
    let args = vec![
        "--session".to_string(),
        "7".to_string(),
        "--repo".to_string(),
        "owner/repo".to_string(),
        "--scope".to_string(),
        "pull-request:42".to_string(),
        "--effect".to_string(),
        "write".to_string(),
        "--reason".to_string(),
        "reviewed release workflow".to_string(),
        "--".to_string(),
        "pr".to_string(),
        "merge".to_string(),
        "42".to_string(),
    ];
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("coordinated gh operation should parse"),
    };

    assert_eq!(parsed.session, Some(7));
    assert_eq!(parsed.repository.as_deref(), Some("owner/repo"));
    assert_eq!(parsed.scope.as_deref(), Some("pull-request:42"));
    assert_eq!(parsed.effect.as_deref(), Some("write"));
    assert_eq!(parsed.reason.as_deref(), Some("reviewed release workflow"));
    assert_eq!(parsed.exec_command, vec!["pr", "merge", "42"]);
}

#[test]
fn parse_accepts_exact_push_remote_inspection() {
    let parsed = match super::parse(&args(&[
        "operations",
        "reconcile",
        "--operation",
        "42",
        "--inspect-remote",
        "--reason",
        "inspect the exact push refs",
    ])) {
        Ok(parsed) => parsed,
        Err(_) => panic!("exact push remote inspection should parse"),
    };

    assert!(parsed.inspect_remote);
    assert_eq!(parsed.operation.as_deref(), Some("42"));
    assert_eq!(parsed.outcome, None);
}

#[test]
fn parse_accepts_pr_check_routing_flags() {
    let args = vec![
        "check".to_string(),
        "--target".to_string(),
        "production".to_string(),
        "--pr".to_string(),
        "42".to_string(),
        "--agent".to_string(),
        "Push2prod".to_string(),
        "--dispatch".to_string(),
        "--cmd".to_string(),
        "codex exec prompt".to_string(),
    ];
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("pr check flags should parse"),
    };

    assert_eq!(parsed.positional, vec!["check"]);
    assert_eq!(parsed.target.as_deref(), Some("production"));
    assert_eq!(parsed.pr_number, Some(42));
    assert_eq!(parsed.agent.as_deref(), Some("Push2prod"));
    assert!(parsed.dispatch);
    assert_eq!(parsed.cmd.as_deref(), Some("codex exec prompt"));
}

/// `review state` is the reviewer's half of the handoff, and the reviewer
/// is a script. `--detail` was already a boolean elsewhere, so the free
/// text is `--note`; this pins that choice against a future rename that
/// would silently drop the text.
#[test]
fn parse_accepts_the_review_ledger_report_flags() {
    let args = [
        "review",
        "state",
        "--repo",
        "Owner/Repo",
        "--pr",
        "42",
        "--type",
        "security",
        "--state",
        "satisfied",
        "--head",
        "abc123",
        "--note",
        "no findings",
        "--completed-for-commit",
        "def456",
        "--verdict",
        "pass",
        "--reviewer-provider",
        "github",
        "--reviewer-model",
        "gpt-reviewer",
    ]
    .map(String::from)
    .to_vec();
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("review state flags should parse"),
    };
    assert_eq!(parsed.positional, vec!["review", "state"]);
    assert_eq!(parsed.repository.as_deref(), Some("Owner/Repo"));
    assert_eq!(parsed.pr_number, Some(42));
    assert_eq!(parsed.review_type.as_deref(), Some("security"));
    assert_eq!(parsed.review_state.as_deref(), Some("satisfied"));
    assert_eq!(parsed.head.as_deref(), Some("abc123"));
    assert_eq!(parsed.note.as_deref(), Some("no findings"));
    assert_eq!(parsed.completed_for_commit.as_deref(), Some("def456"));
    assert_eq!(parsed.verdict.as_deref(), Some("pass"));
    assert_eq!(parsed.reviewer_provider.as_deref(), Some("github"));
    assert_eq!(parsed.reviewer_model.as_deref(), Some("gpt-reviewer"));
    assert!(!parsed.detail, "--detail stays the boolean it already was");
}

#[test]
fn parse_accepts_metadata_only_pull_request_watch_flags() {
    let args = vec![
        "pr".to_string(),
        "start".to_string(),
        "--session".to_string(),
        "17".to_string(),
        "--repo".to_string(),
        "Owner/Repo".to_string(),
        "--pr".to_string(),
        "42".to_string(),
        "--events".to_string(),
        "comments,reviews".to_string(),
        "--seconds".to_string(),
        "90".to_string(),
    ];
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("watch flags should parse"),
    };
    assert_eq!(parsed.positional, vec!["pr", "start"]);
    assert_eq!(parsed.session, Some(17));
    assert_eq!(parsed.repository.as_deref(), Some("Owner/Repo"));
    assert_eq!(parsed.pr_number, Some(42));
    assert_eq!(parsed.events.as_deref(), Some("comments,reviews"));
    assert_eq!(parsed.seconds, Some(90));
}

#[test]
fn parse_accepts_foreground_pr_scheduler_limit() {
    let args = vec![
        "pr".to_string(),
        "tick".to_string(),
        "--limit".to_string(),
        "17".to_string(),
        "--json".to_string(),
    ];
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("scheduler tick flags should parse"),
    };
    assert_eq!(parsed.positional, vec!["pr", "tick"]);
    assert_eq!(parsed.limit, Some(17));
    assert!(parsed.json);
}

#[test]
fn parse_accepts_provider_neutral_delivery_claim_fence() {
    let args = vec![
        "complete".to_string(),
        "--id".to_string(),
        "12".to_string(),
        "--worker".to_string(),
        "chau7-main".to_string(),
        "--generation".to_string(),
        "3".to_string(),
        "--outcome".to_string(),
        "retry".to_string(),
        "--error-code".to_string(),
        "tab_busy".to_string(),
    ];
    let parsed = match super::parse(&args) {
        Ok(parsed) => parsed,
        Err(_) => panic!("delivery completion fence should parse"),
    };
    assert_eq!(parsed.positional, vec!["complete"]);
    assert_eq!(parsed.note_id, Some(12));
    assert_eq!(parsed.worker.as_deref(), Some("chau7-main"));
    assert_eq!(parsed.generation, Some(3));
    assert_eq!(parsed.outcome.as_deref(), Some("retry"));
    assert_eq!(parsed.error_code.as_deref(), Some("tab_busy"));
}

#[test]
fn upstream_relation_names_both_sides_of_divergence() {
    assert_eq!(
        super::upstream_relation(35, 213),
        "diverged: 35 local-only commits, 213 upstream-only commits"
    );
    assert_eq!(
        super::upstream_relation(0, 1),
        "local main behind by 1 commit"
    );
    assert_eq!(
        super::upstream_relation(2, 0),
        "local main ahead by 2 commits"
    );
    assert_eq!(
        super::upstream_relation(0, 0),
        "fetched upstream matches local main"
    );
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

/// `(subcommand, positionals, flags)` -> the refusal, if any.
fn refusal(subcommand: &str, positional: &[&str], flags: &[&str]) -> Option<String> {
    super::flag_refusal(subcommand, &strings(positional), &strings(flags))
}

/// The #285 bug class: a flag valid for some subcommand but not the one
/// given is refused, naming the flag, the subcommand and where it applies.
#[test]
fn a_flag_valid_elsewhere_is_refused_with_where_it_applies() {
    let cases: &[(&str, &[&str], &[&str], &str)] = &[
        (
            "submit",
            &[],
            &["--session", "--claim"],
            "`--claim` is not valid for `broker submit`; it applies to: start, adopt",
        ),
        (
            "status",
            &[],
            &["--verify-only"],
            "`--verify-only` is not valid for `broker status`; it applies to: submit",
        ),
        (
            "gates",
            &["draft"],
            &["--base"],
            "`--base` is not valid for `broker gates draft`; it applies to: start, start-agent, review plan, review run, review tick, review boundary-check, gates scope",
        ),
        (
            "gates",
            &["run"],
            &["--probe"],
            "`--probe` is not valid for `broker gates run`; it applies to: gates doctor",
        ),
        (
            "leases",
            &["plan", "src/lib.rs"],
            &["--ttl"],
            "`--ttl` is not valid for `broker leases plan`; it applies to: resources renew, resources release, leases claim",
        ),
        (
            "status",
            &[],
            &["--", "echo"],
            "`--` (the command separator) is not valid for `broker status`",
        ),
        (
            "finish",
            &[],
            &["--session", "--require"],
            "`--require` is not valid for `broker finish`; it applies to: readiness",
        ),
    ];
    for (subcommand, positional, flags, expected) in cases {
        let message = refusal(subcommand, positional, flags)
            .unwrap_or_else(|| panic!("{subcommand} {positional:?} {flags:?} must refuse"));
        assert!(
            message.starts_with(expected),
            "{subcommand} {positional:?} {flags:?}: {message}"
        );
    }
}

#[test]
fn full_scan_is_only_valid_for_gc_plan_and_apply() {
    assert_eq!(refusal("gc", &["plan"], &["--full-scan"]), None);
    assert_eq!(refusal("gc", &["apply"], &["--full-scan"]), None);
    assert!(refusal("gc", &["sweep"], &["--full-scan"]).is_some());
}

#[test]
fn shared_service_options_are_only_valid_for_gc_plan_and_never_repeat() {
    let flags = ["--service-directory", "--request-key", "--deadline-ms"];
    assert_eq!(refusal("gc", &["plan"], &flags), None);
    for action in [
        "apply",
        "abandon",
        "forget-abandoned",
        "sweep",
        "__continue-artifacts",
    ] {
        for flag in flags {
            assert!(
                refusal("gc", &[action], &[flag]).is_some(),
                "gc {action} must refuse {flag}"
            );
        }
    }
    assert!(refusal("status", &[], &flags).is_some());
    let args = [
        "plan",
        "--service-directory",
        "/private/tmp/service",
        "--request-key",
        "key",
        "--deadline-ms",
        "12345",
    ]
    .map(str::to_owned)
    .to_vec();
    let parsed = super::parse(&args).unwrap();
    assert_eq!(
        parsed.service_directory.as_deref(),
        Some(std::path::Path::new("/private/tmp/service"))
    );
    assert_eq!(parsed.request_key.as_deref(), Some("key"));
    assert_eq!(parsed.deadline_ms, Some(12345));
    for (flag, value) in [
        ("--service-directory", "/private/tmp/other"),
        ("--request-key", "other"),
        ("--deadline-ms", "45678"),
    ] {
        let mut repeated = args.clone();
        repeated.extend([flag.to_owned(), value.to_owned()]);
        assert!(super::parse(&repeated).is_err());
    }
}

/// `adopt --base` keeps the explanation of why no base can apply.
#[test]
fn adopt_base_refusal_keeps_its_explanation() {
    let message = refusal("adopt", &[], &["--base"]).expect("adopt --base refuses");
    assert!(
        message.contains("`--base` is not valid for `broker adopt`"),
        "{message}"
    );
    assert!(message.contains("already has its own history"), "{message}");
    assert!(message.contains("start --base <ref>"), "{message}");
}

#[test]
fn flags_the_subcommand_reads_are_accepted() {
    let cases: &[(&str, &[&str], &[&str])] = &[
        (
            "start",
            &[],
            &["--task", "--base", "--claim", "--path", "--json"],
        ),
        (
            "adopt",
            &["/tmp/x"],
            &["--task", "--claim", "--reuse", "--sync-integration"],
        ),
        (
            "submit",
            &[],
            &["--session", "--verify-only", "--no-cache", "--json"],
        ),
        ("status", &[], &["--summary", "--compact", "--json"]),
        ("gates", &["scope"], &["--base", "--head"]),
        ("gates", &["doctor"], &["--probe", "--only"]),
        ("leases", &["claim", "src/"], &["--session", "--ttl"]),
        ("watch", &["pr", "start"], &["--session", "--repo", "--pr"]),
        ("exec", &[], &["--session", "--"]),
        ("cleanup", &["12"], &["--force"]),
        ("readiness", &[], &["--require"]),
        // An unknown action is held to the union; its handler names it.
        ("gates", &["nonsense"], &["--probe"]),
        // An unknown subcommand is the dispatcher's to report.
        ("no-such-subcommand", &[], &["--claim"]),
    ];
    for (subcommand, positional, flags) in cases {
        assert_eq!(
            refusal(subcommand, positional, flags),
            None,
            "{subcommand} {positional:?} {flags:?}"
        );
    }
}

/// Validation reaches the process as a usage error, exit 2.
#[test]
fn a_refused_flag_is_a_usage_error() {
    let parsed = super::parse(&strings(&["--session", "4", "--claim", "symbol:A"]))
        .unwrap_or_else(|_| panic!("parses"));
    match super::validate_flags("submit", &parsed) {
        Err(UsageError::Exit { code, message }) => {
            assert_eq!(code, crate::exit_status::USAGE);
            assert!(message.contains("`--claim`"), "{message}");
        }
        _ => panic!("submit --claim must be a usage error"),
    }
}

/// Every flag the table names must be one the parser knows; a typo here
/// would otherwise make a flag unusable everywhere.
#[test]
fn every_table_flag_is_a_parsed_flag() {
    for (path, flags) in super::FLAG_RULES {
        for flag in *flags {
            if *flag == "--" {
                continue;
            }
            let result = super::parse(&strings(&[flag, "1"]));
            if let Err(UsageError::Message(message)) = &result {
                assert!(
                    !message.starts_with("unknown flag"),
                    "{path}: {flag} is not a parsed flag"
                );
            }
        }
    }
}

/// The `(path words, flags)` each `aethyme broker ...` line of a help text
/// documents, with `a|b` actions and an optional `[a|b]` action expanded.
fn documented_invocations(text: &str) -> Vec<(Vec<String>, Vec<String>)> {
    // Handled outside this parser: `check-contract` dispatches before it,
    // and the readiness repair verbs belong to the top-level router.
    const ELSEWHERE: &[&str] = &[
        "check-contract",
        "readiness plan",
        "readiness apply",
        "readiness recover",
    ];
    let mut invocations = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix("aethyme broker ") else {
            continue;
        };
        if ELSEWHERE.iter().any(|prefix| rest.starts_with(prefix)) {
            continue;
        }
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        let mut paths: Vec<Vec<String>> = vec![Vec::new()];
        for token in &tokens {
            let optional = token.starts_with('[') && token.ends_with(']');
            let bare = token.trim_start_matches('[').trim_end_matches(']');
            let words: Vec<&str> = bare.split('|').collect();
            let is_action = !words.is_empty()
                && words.iter().all(|word| {
                    !word.is_empty()
                        && word.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                        && !word.starts_with('-')
                });
            if !is_action || (token.starts_with('[') && !optional) {
                break;
            }
            let mut next = Vec::new();
            for path in &paths {
                if optional {
                    next.push(path.clone());
                }
                for word in &words {
                    let mut extended = path.clone();
                    extended.push((*word).to_string());
                    next.push(extended);
                }
            }
            paths = next;
            if optional {
                break;
            }
        }
        if paths.iter().all(Vec::is_empty) {
            continue;
        }
        let mut flags = Vec::new();
        for token in &tokens {
            let trimmed = token.trim_matches(|c| matches!(c, '[' | ']' | '(' | ')' | '`'));
            if trimmed == "--" {
                flags.push("--".to_string());
            }
            for part in trimmed.split('|') {
                let part = part.trim_matches(|c| matches!(c, '[' | ']' | '(' | ')' | '`'));
                if part.len() > 2
                    && part.starts_with("--")
                    && part[2..]
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c == '-')
                {
                    flags.push(part.to_string());
                }
            }
        }
        for path in paths {
            invocations.push((path, flags.clone()));
        }
    }
    invocations
}

/// Every flag `USAGE` documents for a subcommand passes validation, so the
/// table cannot drift from the help text without this failing.
#[test]
fn every_usage_example_passes_flag_validation() {
    let invocations = documented_invocations(super::USAGE);
    assert!(invocations.len() > 100, "found {}", invocations.len());
    for (path, flags) in invocations {
        // Push spellings are public, including flags consumed by the router
        // before the internal command's flag rules run.
        let refusal = if path[0] == "push" {
            let args = path.iter().chain(&flags).cloned().collect::<Vec<_>>();
            let resolution = super::resolve(&args);
            resolution
                .refusal
                .or_else(|| super::flag_refusal(&resolution.args[0], &[], &resolution.args[1..]))
        } else {
            super::flag_refusal(&path[0], &path[1..], &flags)
        };
        assert_eq!(
            refusal,
            None,
            "USAGE documents `broker {}` with {flags:?}",
            path.join(" ")
        );
    }
}

/// The same for the reference manual.
#[test]
fn every_cli_reference_example_passes_flag_validation() {
    let text = include_str!("../../../../../docs/reference/cli.md");
    let migration_rows: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("| `aethyme "))
        .filter_map(|line| {
            line.find("`aethyme broker ")
                .map(|start| &line[start + 1..])
                .and_then(|rest| rest.split('`').next())
        })
        .collect();
    // The reference spells commands the public way (`status readiness`,
    // `advanced leases claim`, `start --adopt`); flag rules key on the
    // internal command, so each example is resolved the way the router
    // resolves it before validation.
    let lines: String = text
        .lines()
        .filter_map(|line| {
            line.find("`aethyme broker ")
                .map(|start| &line[start + 1..])
                .and_then(|rest| rest.split('`').next())
        })
        .map(|line| {
            let words: Vec<String> = line
                .trim_start_matches("aethyme broker ")
                .split_whitespace()
                .map(|word| if word == "[--json]" { "--json" } else { word })
                .map(str::to_string)
                .collect();
            let resolved = super::resolve(&words);
            assert!(
                resolved.refusal.is_none() || migration_rows.contains(&line),
                "cli.md documents a removed spelling outside its migration table: {line}"
            );
            let mut args = resolved.args;
            // `start` merges by flag, as `run_inner` does.
            if args.first().map(String::as_str) == Some("start") {
                let has = |flag: &str| args.iter().any(|arg| arg == flag);
                if has("--adopt") || has("--reuse") || has("--replace-stale") {
                    args[0] = "adopt".to_string();
                } else if has("--cmd") {
                    args[0] = "start-agent".to_string();
                }
            }
            format!("aethyme broker {}\n", args.join(" "))
        })
        .collect();
    let invocations = documented_invocations(&lines);
    assert!(invocations.len() > 50, "found {}", invocations.len());
    for (path, flags) in invocations {
        assert_eq!(
            super::flag_refusal(&path[0], &path[1..], &flags),
            None,
            "cli.md documents `broker {}` with {flags:?}",
            path.join(" ")
        );
    }
}

/// A routine status (read-only by design) may start the GC service's
/// background rebind; a compatibility read-only open may not, whether or not
/// the status is routine. Swapping the two steps of `mark_read_only_snapshot`
/// would let a compatibility open repair, and fails here.
#[test]
fn only_a_compatibility_read_only_open_keeps_the_gc_service_check_from_repairing() {
    fn may_repair(internal_args: &[&str], mode: &super::CompatibilityMode) -> bool {
        let args = strings(internal_args);
        let mut parsed = super::parse(&args[1..]).expect("status arguments parse");
        super::mark_read_only_snapshot(&args, mode, &mut parsed);
        super::gc_service_may_repair(&parsed)
    }
    let normal = super::CompatibilityMode::Normal;
    let compatibility =
        super::CompatibilityMode::ReadOnlySnapshot(super::ReadOnlyCompatibility::default());
    let routine: [&[&str]; 7] = [
        &["status"],
        &["status", "--json"],
        &["status", "--compact", "--json"],
        &["status", "--summary", "--json"],
        &["status", "--session", "17"],
        &["status", "--session", "17", "--json"],
        &["status", "--since-revision", "r1", "--json"],
    ];
    for args in routine {
        assert!(super::routine_status(&strings(args)), "{args:?}");
        assert!(may_repair(args, &normal), "routine {args:?}");
        assert!(!may_repair(args, &compatibility), "compatibility {args:?}");
    }
    assert!(!super::routine_status(&strings(&["status", "--full"])));
    assert!(may_repair(&["status", "--full", "--json"], &normal));
    assert!(!may_repair(&["status", "--full", "--json"], &compatibility));
}

/// `gc service …` is service administration: none of its actions surfaces
/// (and marks delivered) a session's advisories or touches a task lease, so
/// the `gc service status` child a routine status may start delivers nothing.
#[test]
fn gc_service_administration_surfaces_no_advisories_and_does_no_session_work() {
    fn classify(public_args: &[&str]) -> (bool, super::TaskLeaseCommandClass) {
        let resolution = super::surface::resolve(&strings(public_args));
        assert!(resolution.refusal.is_none(), "{public_args:?}");
        let subcommand = resolution.args.first().expect("resolved command");
        let parsed = super::parse(&resolution.args[1..]).expect("normalized command parses");
        (
            super::surfaces_command_advisories(subcommand, &parsed),
            super::task_lease_command_class(subcommand, &parsed),
        )
    }
    use super::TaskLeaseCommandClass::{NoSessionWork, ObservationOnly};
    for action in [
        "status",
        "refresh",
        "plan",
        "install",
        "activate",
        "deactivate",
        "uninstall",
    ] {
        assert_eq!(
            classify(&["gc", "service", action, "--json"]),
            (false, NoSessionWork),
            "gc service {action}"
        );
    }
    assert_eq!(classify(&["gc", "plan"]), (true, ObservationOnly));
    assert!(classify(&["status", "--json"]).0);
}

#[test]
fn a_read_only_refusal_names_the_cause_the_fix_and_the_snapshot_alternative() {
    let mut parsed = super::parse(&[]).unwrap_or_else(|_| panic!("empty parse"));
    parsed.read_only_snapshot = true;
    parsed.read_only_compatibility = Some(super::ReadOnlyCompatibility {
        cause: "repository deployment requires an embedded upgrade".into(),
        remediation: Some("run `aethyme upgrade plan --repo .`".into()),
    });
    let UsageError::Message(message) =
        super::read_only_refusal(&parsed, "`--refresh`", "run it without --refresh")
    else {
        panic!("a read-only refusal is a plain usage message");
    };
    assert_eq!(
        message,
        "`--refresh` writes broker state, so it is unavailable while this repository runs \
         broker diagnostics as a read-only compatibility snapshot: repository deployment \
         requires an embedded upgrade.\n\
         To restore it: run `aethyme upgrade plan --repo .`.\n\
         For the recorded snapshot now: run it without --refresh"
    );
}

#[test]
fn identity_recovery_usage_names_the_dispatched_command() {
    let resolved = super::resolve(&args(&["gc", "storage", "identity", "plan"]));
    assert!(resolved.refusal.is_none(), "{:?}", resolved.refusal);
    assert_eq!(resolved.args, args(&["storage", "identity", "plan"]));
    // Include public-surface normalization and the actual dispatcher without
    // the outer command metrics, which would open repository state.
    let Err(UsageError::Message(message)) =
        super::run_inner(&resolved.args, &super::CompatibilityMode::Normal)
    else {
        panic!("missing identity recovery paths should report usage before opening state");
    };
    assert!(
        message.starts_with("usage: aethyme broker gc storage identity <plan|apply> "),
        "{message}"
    );
    assert!(message.contains("--confirm <old-sha256:new-sha256:owner-marker-sha256>"));
}

/// A refusal that carries a structured action (a closed session whose
/// checkout must be restored) puts it under `error.action` in `--json`.
#[test]
fn a_json_refusal_carries_its_structured_restore_action() {
    use super::{ErrorRendering, error_output_for_command};

    let args = ["status", "--session", "7", "--json"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    crate::session_auto_close::set_refusal_action_for_test(
        crate::session_auto_close::RestoreRequired {
            session_id: 7,
            path: "/pool/checkout".into(),
            command: "aethyme broker start --reuse '/pool/checkout'".into(),
        }
        .json(),
    );
    let (_, rendering) =
        error_output_for_command(&args, crate::exit_status::REFUSED, "closed", false);
    let ErrorRendering::Json(rendered) = rendering else {
        panic!("JSON mode renders a JSON error envelope");
    };
    let value: serde_json::Value = serde_json::from_str(&rendered).unwrap();
    assert_eq!(value["error"]["action"]["code"], "restore_required");
    assert_eq!(
        value["error"]["action"]["command"],
        "aethyme broker start --reuse '/pool/checkout'"
    );
    assert_eq!(value["error"]["action"]["session_id"], 7);
    // Taken once: a later error does not repeat it.
    let (_, rendering) =
        error_output_for_command(&args, crate::exit_status::REFUSED, "other", false);
    let ErrorRendering::Json(rendered) = rendering else {
        panic!("JSON mode renders a JSON error envelope");
    };
    let value: serde_json::Value = serde_json::from_str(&rendered).unwrap();
    assert!(value["error"].get("action").is_none(), "{value}");
}

#[test]
fn json_errors_use_one_versioned_envelope_and_respect_child_argument_boundary() {
    use super::{ErrorRendering, error_output_for_command, json_requested};

    let args = ["leases", "claim", "--json"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    assert!(json_requested(&args));
    let (code, rendering) =
        error_output_for_command(&args, crate::exit_status::REFUSED, "not available", false);
    assert_eq!(code, crate::exit_status::REFUSED);
    let ErrorRendering::Json(rendered) = rendering else {
        panic!("JSON mode renders a JSON error envelope");
    };
    let value: serde_json::Value = serde_json::from_str(&rendered).unwrap();
    assert_eq!(value["schema"], "aethyme.broker-error/v1");
    assert_eq!(value["error"]["code"], crate::exit_status::REFUSED);
    assert_eq!(value["error"]["message"], "not available");

    let alias_args = ["leases", "claim", "--json-output"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    assert!(json_requested(&alias_args));

    let value_named_like_json = ["start", "--task", "--json", "--bogus"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    assert!(!json_requested(&value_named_like_json));

    for value_flag in super::VALUE_FLAGS {
        let value_named_like_json = [(*value_flag).to_string(), "--json".to_string()];
        assert!(
            !json_requested(&value_named_like_json),
            "{value_flag} consumes its following value, even when it looks like a JSON switch"
        );
    }

    let explicit_json_after_value = ["start", "--task", "fixture", "--json-output"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    assert!(json_requested(&explicit_json_after_value));
    let parsed = match super::parse(&explicit_json_after_value) {
        Ok(parsed) => parsed,
        Err(_) => panic!("--json-output is accepted as the JSON alias"),
    };
    assert!(parsed.json);

    let child_args = ["advanced", "exec", "--", "echo", "--json"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    assert!(!json_requested(&child_args));
    assert_eq!(
        error_output_for_command(&child_args, 7, "child failed", false),
        (7, ErrorRendering::Text("child failed".into()))
    );
}

#[test]
fn an_error_after_a_report_keeps_its_exit_code_without_a_second_json_document() {
    use super::{ErrorRendering, error_output_for_command};

    let args = ["finish", "--json"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let recovery = "blocked; recover with broker reconcile --plan reviewed-digest";
    let (code, rendering) =
        error_output_for_command(&args, crate::exit_status::REFUSED, recovery, true);
    assert_eq!(code, crate::exit_status::REFUSED);
    assert_eq!(rendering, ErrorRendering::Diagnostic(recovery.into()));

    let report = serde_json::json!({
        "status": "blocked",
        "closed": false,
    });
    let mut stdout = serde_json::to_vec(&report).unwrap();
    stdout.push(b'\n');
    if let ErrorRendering::Json(error) = rendering {
        stdout.extend_from_slice(error.as_bytes());
        stdout.push(b'\n');
    }
    let only_report: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(only_report["status"], "blocked");
    assert_eq!(only_report["closed"], false);
}

#[test]
fn a_partial_report_write_suppresses_fallback_json_and_keeps_its_exit_code() {
    use std::io::{self, Write};

    use super::{ErrorRendering, error_output_for_command};

    struct PrefixThenBrokenPipe {
        bytes: Vec<u8>,
        first_write: bool,
    }

    impl Write for PrefixThenBrokenPipe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.first_write {
                self.first_write = false;
                let count = bytes.len().min(4);
                self.bytes.extend_from_slice(&bytes[..count]);
                Ok(count)
            } else {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let before = crate::cli_output::snapshot();
    let mut writer = PrefixThenBrokenPipe {
        bytes: Vec::new(),
        first_write: true,
    };
    crate::cli_output::write_line_and_record(&mut writer, "report");
    assert_eq!(writer.bytes, b"repo");

    let attempted = crate::cli_output::output_attempted_since(before);
    assert!(attempted);
    let args = ["finish", "--json"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let recovery = "blocked; recover with broker reconcile --plan reviewed-digest";
    let (code, rendering) =
        error_output_for_command(&args, crate::exit_status::REFUSED, recovery, attempted);
    assert_eq!(code, crate::exit_status::REFUSED);
    assert_eq!(rendering, ErrorRendering::Diagnostic(recovery.into()));
}

#[test]
fn service_plan_flags_are_scoped_to_the_read_only_plan_command() {
    let args = [
        "pr",
        "service",
        "plan",
        "--broker-bin",
        "/pinned/router",
        "--seconds",
        "300",
        "--json",
    ]
    .map(str::to_owned);
    let parsed = super::parse(&args).unwrap();
    super::validate_flags("watch", &parsed).unwrap();
    assert_eq!(
        parsed.broker_bin.as_deref(),
        Some(std::path::Path::new("/pinned/router"))
    );
    assert_eq!(parsed.seconds, Some(300));
    assert!(parsed.json);
    let args = ["pr", "tick", "--broker-bin", "/pinned/router"].map(str::to_owned);
    let parsed = super::parse(&args).unwrap();
    assert!(super::validate_flags("watch", &parsed).is_err());
}

#[test]
fn invalid_service_plan_requests_refuse_before_broker_discovery() {
    for (args, expected) in [
        (vec!["pr", "service", "unknown-action"], "requires plan"),
        (vec!["pr", "service", "plan", "extra"], "requires plan"),
        (vec!["pr", "service", "plan"], "requires --broker-bin"),
        (
            vec!["pr", "service", "plan", "--broker-bin", "relative"],
            "requires --broker-bin",
        ),
        (
            vec![
                "pr",
                "service",
                "plan",
                "--broker-bin",
                "/missing",
                "--seconds",
                "119",
            ],
            "120..3600",
        ),
    ] {
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        let parsed = super::parse(&args).unwrap();
        let Err(UsageError::Message(message)) = super::watch::run_pull_request_watch(parsed) else {
            panic!("invalid service plan must refuse before repository lookup");
        };
        assert!(message.contains(expected), "{message}");
    }
}

#[test]
fn service_install_requires_confirmation_before_broker_discovery() {
    for confirmation in [None, Some("short")] {
        let mut args = vec![
            "pr",
            "service",
            "install",
            "--broker-bin",
            "/missing/router",
        ];
        if let Some(value) = confirmation {
            args.extend(["--confirm", value]);
        }
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        let parsed = super::parse(&args).unwrap();
        super::validate_flags("watch", &parsed).unwrap();
        let Err(UsageError::Message(message)) = super::watch::run_pull_request_watch(parsed) else {
            panic!("missing or invalid confirmation must refuse before broker discovery");
        };
        assert!(message.contains("requires --confirm"), "{message}");
    }
    let args = ["pr", "service", "plan", "--confirm", "unexpected"].map(str::to_owned);
    let parsed = super::parse(&args).unwrap();
    assert!(super::validate_flags("watch", &parsed).is_err());
}

#[test]
fn service_lifecycle_confirmation_and_flag_scope_precede_broker_discovery() {
    for action in ["activate", "deactivate"] {
        for confirmation in [None, Some("short")] {
            let mut args = vec!["pr", "service", action];
            if let Some(value) = confirmation {
                args.extend(["--confirm", value]);
            }
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let parsed = super::parse(&args).unwrap();
            super::validate_flags("watch", &parsed).unwrap();
            let Err(UsageError::Message(message)) = super::watch::run_pull_request_watch(parsed)
            else {
                panic!("confirmation must precede broker discovery");
            };
            assert!(message.contains("requires --confirm"), "{message}");
        }
    }
    for args in [
        ["pr", "service", "status", "--confirm", "unexpected"],
        ["pr", "service", "activate", "--broker-bin", "/missing"],
    ] {
        let parsed = super::parse(&args.map(str::to_owned)).unwrap();
        assert!(super::validate_flags("watch", &parsed).is_err());
    }
}

#[test]
fn scheduled_gc_flags_require_specific_actions_and_confirmation_format() {
    for action in ["install", "activate", "deactivate", "uninstall"] {
        let parsed = super::parse(&strings(&[
            "service",
            action,
            "--confirm",
            &"a".repeat(64),
            "--json",
        ]))
        .unwrap_or_else(|_| panic!("service confirmation parses"));
        assert!(super::validate_flags("gc", &parsed).is_ok());
        assert!(super::gc_storage::service_confirmation(&parsed).is_ok());
    }
    for action in ["plan", "status"] {
        let parsed = super::parse(&strings(&["service", action, "--confirm", &"a".repeat(64)]))
            .unwrap_or_else(|_| panic!("parse before action validation"));
        assert!(super::validate_flags("gc", &parsed).is_err());
    }
    let parsed = super::parse(&strings(&[
        "service",
        "install",
        "--confirm",
        "not-a-digest",
    ]))
    .unwrap_or_else(|_| panic!("parse before digest validation"));
    assert!(super::gc_storage::service_confirmation(&parsed).is_err());
}

/// Commands that can delete resolve Git with a fresh probe, never the cache.
#[test]
fn deleting_commands_require_a_fresh_git_probe() {
    let args = |words: &[&str]| {
        words
            .iter()
            .map(|word| (*word).to_string())
            .collect::<Vec<_>>()
    };
    for deleting in [
        &["reclaim", "apply"][..],
        &["reclaim", "plan"][..],
        &["finish"][..],
        &["close"][..],
        &["cleanup"][..],
        &["gc", "apply"][..],
        &["storage", "apply"][..],
        &["worktrees"][..],
    ] {
        assert!(
            super::command_can_discard_work(&args(deleting)),
            "{deleting:?}"
        );
    }
    for reading in [
        &["status"][..],
        &["hooks", "status"][..],
        &["push"][..],
        &["gc", "__check-due", "/repo"][..],
    ] {
        assert!(
            !super::command_can_discard_work(&args(reading)),
            "{reading:?}"
        );
    }
}
