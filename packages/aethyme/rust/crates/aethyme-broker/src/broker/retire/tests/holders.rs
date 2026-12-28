//! Leases, holders and producers that keep a checkout.

use super::*;

/// Implicit (diff-derived) leases left on a closed session do not keep
/// its checkout: they are released and the checkout retires.
#[test]
fn a_closed_sessions_implicit_leases_do_not_keep_its_checkout() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "stale implicit lease", |_| {});
    broker
        .store()
        .set_implicit_leases(session.id, &["base.txt".to_string()])
        .unwrap();
    assert!(
        !broker
            .store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[session.id], crate::clock::epoch_ms())
            .unwrap()
            .is_empty()
    );

    let report = run(&mut broker);

    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(retired_away(&worktree));
    assert!(
        broker
            .store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[session.id], crate::clock::epoch_ms())
            .unwrap()
            .is_empty()
    );
}

/// A live holder (same pid and start time) keeps a closed checkout only
/// while it has not moved on: once the same process is bound to a newer
/// session after this one closed, the strip pass strips it. A process in
/// the checkout still keeps it.
#[test]
fn a_holder_that_moved_on_to_a_newer_session_does_not_keep_a_closed_checkout() {
    let Some(table) = crate::session_holder::ProcessTable::snapshot() else {
        return;
    };
    let Some(me) = table.process(i64::from(std::process::id())) else {
        return;
    };
    let (_owner, _storage, mut broker) = fixture();
    let (older, older_worktree) = closed_with_dependencies(&mut broker, "older task");
    let bind = |broker: &mut crate::Broker, session_id: i64| {
        broker
            .store()
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session_id),
                Some(&crate::events::session_holder_bound_payload(
                    &me, "fixture", None,
                )),
            )
            .unwrap();
    };
    bind(&mut broker, older.id);

    let kept = strip_pass(&broker);
    assert_eq!(kept.refused.get("holder_alive"), Some(&1), "{kept:#?}");
    assert!(older_worktree.join("node_modules").exists());

    std::thread::sleep(Duration::from_millis(20));
    let newer = broker.start_worktree("newer task", None).unwrap();
    bind(&mut broker, newer.id);
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
            pid: std::process::id(),
            command: "node".into(),
            descriptor: "cwd".into(),
            file_type: Some("DIR".into()),
            path: std::fs::canonicalize(&older_worktree).unwrap(),
        }]),
    ));
    let in_use = strip_pass(&broker);
    assert_eq!(
        in_use.refused.get("process_using_checkout"),
        Some(&1),
        "{in_use:#?}"
    );
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));

    let stripped = strip_pass(&broker);

    assert_eq!(stripped.checkouts_stripped, 1, "{stripped:#?}");
    assert!(!older_worktree.join("node_modules").exists());
}

/// A session idle past the artifact max age ignores a guarded command's
/// stale receipt, but a command that is in fact running still holds the
/// checkout's artifact-use lock: the strip refuses as `checkout_busy`
/// and removes nothing. Mutation caught: letting the ignored receipt
/// skip the lock.
#[test]
fn a_live_guarded_command_with_an_old_receipt_still_refuses_as_checkout_busy() {
    let (_owner, _storage, mut broker) = fixture();
    exclude_node_modules(&broker);
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));
    let open = broker
        .start_worktree("old receipt, live command", None)
        .unwrap();
    let worktree = PathBuf::from(&open.worktree_path);
    std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
    std::fs::write(
        worktree.join(".aethyme/prepare.toml"),
        "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
             required_for_hooks = false\n",
    )
    .unwrap();
    std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
    std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
    std::fs::write(
        worktree.join("node_modules/.modules.yaml"),
        "layoutVersion: 5\n",
    )
    .unwrap();
    let receipt = broker.store().begin_guarded_exec_receipt(open.id).unwrap();
    broker
        .store()
        .mark_guarded_exec_running(open.id, &receipt)
        .unwrap();
    let now = crate::clock::epoch_ms();
    let long_ago = now - 48 * 3_600_000;
    broker
        .store()
        .connection()
        .execute(
            "UPDATE guarded_exec_receipts SET created_at_ms = ?1, updated_at_ms = ?1 \
                 WHERE receipt_id = ?2",
            rusqlite::params![long_ago, receipt],
        )
        .unwrap();
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
            rusqlite::params![long_ago, open.id],
        )
        .unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(40 * 3_600);
    crate::worktree_status_activity::age_tree_for_test(&worktree, old);
    let admin = PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]).trim());
    for name in ["index", "HEAD", "logs/HEAD"] {
        std::fs::File::options()
            .write(true)
            .open(admin.join(name))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let crate::file_lock::artifact_use::ArtifactUseScopeAdmission::Admitted(_running) =
        crate::file_lock::artifact_use::begin_artifact_use_scope(broker.main_root(), &worktree)
            .unwrap()
    else {
        panic!("artifact-use scope admitted");
    };
    let far = Instant::now() + Duration::from_secs(600);
    let mut run = broker
        .begin_checkout_retirement_run(far)
        .unwrap()
        .expect("open paths resolve");
    let report = broker.strip_idle_open_checkouts(&mut run, far, 100);
    assert_eq!(
        report.strip.refused.get("checkout_busy"),
        Some(&1),
        "{report:#?}"
    );
    assert_eq!(
        report.strip.refused.get("operation_unresolved"),
        None,
        "{report:#?}"
    );
    assert!(worktree.join("node_modules").exists());
    crate::session_holder::set_process_use_snapshot_for_tests(None);
}

/// Marker of a producer that is not proved gone (no recorded process
/// identity) keeps the checkout as `artifact_use_unproven`, a transient
/// keep; the 3-day deadline overrides it; a producer proved gone does
/// not keep it at all.
#[cfg(unix)]
#[test]
fn an_unproven_artifact_producer_keeps_the_checkout_until_the_deadline() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "unproven marker", |_| {});
    let marker = crate::file_lock::artifact_use::write_running_marker_for_test(
        broker.main_root(),
        &worktree,
        "no-identity",
        None,
    )
    .unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };

    assert_eq!(report.retired_clean, 0, "{report:#?}");
    assert!(worktree.exists(), "{report:#?}");
    let counts = recorder.totals().1;
    assert_eq!(
        counts
            .get("checkout_retirement_kept_artifact_use_unproven")
            .copied(),
        Some(1),
        "{counts:?}"
    );
    assert_eq!(
        counts.get("checkout_retirement_artifact_markers_passed"),
        None
    );

    // Past the 3-day deadline a transient keep is overridden.
    let old = crate::clock::epoch_ms() - 4 * 24 * 3_600_000;
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET last_activity_at = ?1, closed_at = ?1 WHERE id = ?2",
            rusqlite::params![old, session.id],
        )
        .unwrap();
    broker.forget_keep(session.id);
    let report = run(&mut broker);
    assert_eq!(report.retired_forced, 1, "{report:#?}");
    assert!(retired_away(&worktree));
    drop(marker);
}

/// A marker whose producer is proved gone is passed.
#[cfg(unix)]
#[test]
fn an_exited_artifact_producer_does_not_keep_the_checkout() {
    use std::os::unix::process::CommandExt;
    let (_owner, _storage, mut broker) = fixture();
    let (_session, worktree) = closed(&mut broker, "exited marker", |_| {});
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = i32::try_from(child.id()).unwrap();
    let identity = crate::file_lock::artifact_use::ProcessStartIdentity::capture(pid, pid).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !crate::gates::gate_process_group_absent(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    crate::file_lock::artifact_use::write_running_marker_for_test(
        broker.main_root(),
        &worktree,
        "exited",
        Some(identity),
    )
    .unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };

    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(retired_away(&worktree));
    assert!(
        recorder
            .totals()
            .1
            .get("checkout_retirement_artifact_markers_passed")
            .is_some_and(|count| *count >= 1)
    );
}
