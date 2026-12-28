//! Stripping open sessions nobody uses.

use super::*;

/// An idle open session whose preparation declares the top-level
/// `node_modules/` and a file inside a Python environment loses the
/// proved environment root and the proved pnpm workspace members with
/// the root; what the closed-checkout proofs refuse is kept with their
/// reason; preparation then reads not current. With the top-level
/// `node_modules` unprovable, members are kept as `member_root_kept`.
#[test]
fn the_idle_strip_takes_environment_roots_and_members_with_their_root() {
    let (_owner, _storage, mut broker) = fixture();
    exclude_node_modules(&broker);
    std::fs::write(
        broker.main_root().join(".git/info/exclude"),
        "node_modules/\n.venv/\n",
    )
    .unwrap();
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));
    let prepare = "schema_version = 1\n\n[[steps]]\nname = \"js\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
             required_for_hooks = false\n\n[[steps]]\nname = \"py\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"tools/.venv/bin/tool\", \"tools/.venv/bin/python\", \"bad/.venv/bin/tool\", \"bad/.venv/bin/python\", \"pip/.venv/bin/ruff\"]\n\
             cache = \"repository_shared\"\nrequired_for_hooks = false\n";
    let session_with = |broker: &mut crate::Broker, task: &str, root_marker: bool| {
        let open = broker.start_worktree(task, None).unwrap();
        let worktree = PathBuf::from(&open.worktree_path);
        std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
        std::fs::write(worktree.join(".aethyme/prepare.toml"), prepare).unwrap();
        // The top-level install, with pnpm's shim in its `.bin` (its
        // `.pnpm` store or `.modules.yaml` is what proves it).
        if root_marker {
            std::fs::create_dir_all(worktree.join("node_modules/.pnpm/dep@1/node_modules/dep"))
                .unwrap();
        }
        std::fs::create_dir_all(worktree.join("node_modules/.bin")).unwrap();
        std::fs::write(worktree.join("node_modules/.bin/tsc"), "#!/bin/sh\n").unwrap();
        if root_marker {
            std::fs::write(
                worktree.join("node_modules/.modules.yaml"),
                "layoutVersion: 5\n",
            )
            .unwrap();
        }
        // A pnpm workspace member: links into the store and a shim.
        let member = worktree.join("apps/a/node_modules");
        std::fs::create_dir_all(member.join(".bin")).unwrap();
        std::os::unix::fs::symlink(
            "../../../node_modules/.pnpm/dep@1/node_modules/dep",
            member.join("dep"),
        )
        .unwrap();
        std::fs::write(
            member.join(".bin/tsc"),
            "#!/bin/sh\nexport NODE_PATH=\"/r/node_modules/.pnpm/dep@1/node_modules\"\n",
        )
        .unwrap();
        // A member holding a file of its own: not a proved member.
        std::fs::create_dir_all(worktree.join("apps/b/node_modules")).unwrap();
        std::fs::write(worktree.join("apps/b/node_modules/cache.js"), "x\n").unwrap();
        // A Python environment containing a declared output.
        std::fs::create_dir_all(worktree.join("tools/.venv/bin")).unwrap();
        std::fs::write(worktree.join("tools/.venv/pyvenv.cfg"), "home = /usr\n").unwrap();
        std::fs::write(worktree.join("tools/.venv/bin/tool"), "#!/bin/sh\n").unwrap();
        // One holding something besides the environment layout.
        std::fs::create_dir_all(worktree.join("bad/.venv/bin")).unwrap();
        std::fs::write(worktree.join("bad/.venv/pyvenv.cfg"), "home = /usr\n").unwrap();
        std::fs::write(worktree.join("bad/.venv/bin/tool"), "#!/bin/sh\n").unwrap();
        std::fs::write(worktree.join("bad/.venv/notes.txt"), "mine\n").unwrap();
        // An environment a step only installs into (its interpreter is
        // not a declared output): creation is not proved.
        std::fs::create_dir_all(worktree.join("pip/.venv/bin")).unwrap();
        std::fs::write(worktree.join("pip/.venv/pyvenv.cfg"), "home = /usr\n").unwrap();
        std::fs::write(worktree.join("pip/.venv/bin/ruff"), "#!/bin/sh\n").unwrap();
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![crate::clock::epoch_ms() - 5 * 3_600_000, open.id],
            )
            .unwrap();
        crate::worktree_status_activity::age_tree_for_test(
            &worktree,
            std::time::SystemTime::now() - Duration::from_secs(10 * 3_600),
        );
        let admin = PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]).trim());
        for name in ["index", "HEAD", "logs/HEAD"] {
            std::fs::File::options()
                .write(true)
                .open(admin.join(name))
                .unwrap()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(10 * 3_600))
                .unwrap();
        }
        (open, worktree)
    };
    let pass = |broker: &mut crate::Broker| {
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        broker.strip_idle_open_checkouts(&mut run, far, 100)
    };

    let (open, worktree) = session_with(&mut broker, "venv and members", true);
    let report = pass(&mut broker);

    assert_eq!(report.strip.checkouts_stripped, 1, "{report:#?}");
    assert!(!worktree.join("node_modules").exists(), "{report:#?}");
    assert!(
        !worktree.join("apps/a/node_modules").exists(),
        "{report:#?}"
    );
    assert!(!worktree.join("tools/.venv").exists(), "{report:#?}");
    assert!(worktree.join("apps/b/node_modules/cache.js").exists());
    assert!(worktree.join("bad/.venv/notes.txt").exists());
    assert!(worktree.join("pip/.venv/bin/ruff").exists());
    assert_eq!(
        report
            .strip
            .refused
            .get("environment_root_creation_unproven"),
        Some(&1),
        "{report:#?}"
    );
    assert_eq!(
        report.strip.refused.get("witness_missing"),
        Some(&1),
        "{report:#?}"
    );
    assert_eq!(
        report.strip.refused.get("unexpected_content"),
        Some(&1),
        "{report:#?}"
    );
    let kinds = &report.by_kind;
    assert_eq!(kinds["node_modules"].removed, 1, "{kinds:?}");
    assert_eq!(kinds["node_modules_member"].removed, 1, "{kinds:?}");
    assert_eq!(kinds["node_modules_member"].kept, 1, "{kinds:?}");
    assert_eq!(kinds["venv"].removed, 1, "{kinds:?}");
    assert_eq!(kinds["venv"].kept, 2, "{kinds:?}");
    // `submit prepare` sees the work to do: the declared file inside
    // the environment is missing and the strip marker stands.
    assert!(crate::preparation::stripped_since_prepared(
        broker.main_root(),
        open.id
    ));
    assert_ne!(
        broker.preparation_status(open.id).unwrap().state,
        crate::PreparationState::Current
    );

    // The top-level `node_modules` cannot be proved: its members stay.
    let (_other, kept) = session_with(&mut broker, "root kept", false);
    let report = pass(&mut broker);
    assert!(kept.join("node_modules").exists(), "{report:#?}");
    assert!(
        std::fs::symlink_metadata(kept.join("apps/a/node_modules/dep")).is_ok(),
        "{report:#?}"
    );
    assert_eq!(
        report.strip.refused.get("member_root_kept"),
        Some(&2),
        "{report:#?}"
    );
    assert!(!kept.join("tools/.venv").exists(), "{report:#?}");

    // The top-level `node_modules` proves but its move fails: members
    // proved alongside it stay with it.
    let (_third, failed) = session_with(&mut broker, "root move fails", true);
    crate::broker::strip::FAIL_MOVE_FOR_TEST
        .with(|cell| *cell.borrow_mut() = Some("node_modules".into()));
    let report = pass(&mut broker);
    crate::broker::strip::FAIL_MOVE_FOR_TEST.with(|cell| *cell.borrow_mut() = None);
    assert!(failed.join("node_modules/.bin/tsc").exists(), "{report:#?}");
    assert!(
        std::fs::symlink_metadata(failed.join("apps/a/node_modules/dep")).is_ok(),
        "{report:#?}"
    );
    assert_eq!(
        report.strip.refused.get("move_failed"),
        Some(&1),
        "{report:#?}"
    );
    assert_eq!(
        report.strip.move_failed_causes.get("rename.denied"),
        Some(&1),
        "{report:#?}"
    );
    assert_eq!(
        report.strip.refused.get("member_root_kept"),
        Some(&2),
        "{report:#?}"
    );
    crate::session_holder::set_process_use_snapshot_for_tests(None);
}

/// A member kept as `witness_missing` under the earlier rules is looked
/// at again once the rules version moved, even though the session is
/// recorded as handled and the root `node_modules` is gone by then.
#[test]
fn a_rules_bump_reexamines_members_kept_under_the_old_rule() {
    let (_owner, _storage, mut broker) = fixture();
    exclude_node_modules(&broker);
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));
    let open = broker.start_worktree("rules bump", None).unwrap();
    let worktree = PathBuf::from(&open.worktree_path);
    std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
    std::fs::write(
        worktree.join(".aethyme/prepare.toml"),
        "schema_version = 1\n\n[[steps]]\nname = \"js\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
             required_for_hooks = false\n",
    )
    .unwrap();
    std::fs::create_dir_all(worktree.join("node_modules/.pnpm/dep@1/node_modules/dep")).unwrap();
    std::fs::write(
        worktree.join("node_modules/.modules.yaml"),
        "layoutVersion: 5\n",
    )
    .unwrap();
    let member = worktree.join("apps/a/node_modules");
    std::fs::create_dir_all(member.join(".bin")).unwrap();
    std::os::unix::fs::symlink(
        "../../../node_modules/.pnpm/dep@1/node_modules/dep",
        member.join("dep"),
    )
    .unwrap();
    std::fs::write(
        member.join(".bin/tsx"),
        "#!/bin/sh\nexport NODE_PATH=\"/r/node_modules/.pnpm/dep@1/node_modules\"\n",
    )
    .unwrap();
    // Something the proof does not allow keeps the member.
    std::fs::create_dir_all(member.join(".unknown")).unwrap();
    let activity = crate::clock::epoch_ms() - 5 * 3_600_000;
    let age = |broker: &mut crate::Broker| {
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![activity, open.id],
            )
            .unwrap();
        crate::worktree_status_activity::age_tree_for_test(
            &worktree,
            std::time::SystemTime::now() - Duration::from_secs(10 * 3_600),
        );
        let admin = PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]).trim());
        for name in ["index", "HEAD", "logs/HEAD"] {
            std::fs::File::options()
                .write(true)
                .open(admin.join(name))
                .unwrap()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(10 * 3_600))
                .unwrap();
        }
    };
    let pass = |broker: &mut crate::Broker| {
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        broker.strip_idle_open_checkouts(&mut run, far, 100)
    };
    age(&mut broker);
    let report = pass(&mut broker);
    assert!(!worktree.join("node_modules").exists(), "{report:#?}");
    assert!(member.join("dep").symlink_metadata().is_ok(), "{report:#?}");

    // The member now fits the rules, but the session is handled.
    std::fs::remove_dir(member.join(".unknown")).unwrap();
    age(&mut broker);
    let report = pass(&mut broker);
    assert!(member.join("dep").symlink_metadata().is_ok(), "{report:#?}");

    // The rules version moved: the session is examined once more.
    broker
        .update_meta_json(
            crate::broker::strip_idle::IDLE_STRIP_RULES_KEY,
            |rules: &mut u32| {
                *rules = 3;
            },
        )
        .unwrap();
    age(&mut broker);
    let report = pass(&mut broker);
    assert!(!member.exists(), "{report:#?}");
    crate::session_holder::set_process_use_snapshot_for_tests(None);
}

/// End to end with steps that really create their outputs: after an
/// idle strip removed the top-level `node_modules`, a pnpm member and a
/// Python environment whose interpreter a step declares,
/// `submit prepare` recreates all three and reads current again.
#[test]
fn submit_prepare_after_an_idle_strip_recreates_what_was_removed() {
    let (_owner, storage, mut broker) = fixture();
    std::fs::write(
        broker.main_root().join(".git/info/exclude"),
        "node_modules/\n.venv/\n",
    )
    .unwrap();
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));
    let open = broker.start_worktree("prepare restores", None).unwrap();
    let worktree = PathBuf::from(&open.worktree_path);
    std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
    std::fs::write(
        worktree.join(".aethyme/prepare.toml"),
        "schema_version = 1\n\
             [[steps]]\nname = \"js\"\n\
             command = [\"/bin/sh\", \"-c\", \"mkdir -p node_modules/.pnpm/d@1/node_modules/d node_modules/.bin apps/a/node_modules && touch node_modules/.modules.yaml && ln -sfn ../../../node_modules/.pnpm/d@1/node_modules/d apps/a/node_modules/d\"]\n\
             outputs = [\"node_modules/\"]\nrequired_for_hooks = false\n\
             [[steps]]\nname = \"py\"\n\
             command = [\"/bin/sh\", \"-c\", \"mkdir -p tools/.venv/bin && echo 'home = /usr' > tools/.venv/pyvenv.cfg && touch tools/.venv/bin/python\"]\n\
             outputs = [\"tools/.venv/bin/python\"]\nrequired_for_hooks = false\n",
    )
    .unwrap();
    let config = crate::preparation::load_config(&worktree).unwrap().unwrap();
    let policy = crate::broker::gate_trust::GatePolicy::from_parts(&[], Some(&config));
    crate::broker::gate_trust::record_trust_for_host_state(
        broker.main_root(),
        &storage.options().host_state_dir.unwrap(),
        &[policy.policy_sha256.as_str()],
        "idle strip prepare fixture",
    )
    .unwrap();
    broker
        .prepare_session(open.id, false, Duration::ZERO)
        .expect("the first preparation runs");
    assert!(worktree.join("tools/.venv/bin/python").is_file());

    // Idle for hours, nobody in it.
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
            rusqlite::params![crate::clock::epoch_ms() - 5 * 3_600_000, open.id],
        )
        .unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(10 * 3_600);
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
    let far = Instant::now() + Duration::from_secs(600);
    let mut run = broker
        .begin_checkout_retirement_run(far)
        .unwrap()
        .expect("open paths resolve");
    let report = broker.strip_idle_open_checkouts(&mut run, far, 100);
    assert_eq!(report.strip.checkouts_stripped, 1, "{report:#?}");
    assert!(!worktree.join("node_modules").exists(), "{report:#?}");
    assert!(
        !worktree.join("apps/a/node_modules").exists(),
        "{report:#?}"
    );
    assert!(!worktree.join("tools/.venv").exists(), "{report:#?}");
    assert_ne!(
        broker.preparation_status(open.id).unwrap().state,
        crate::PreparationState::Current
    );

    broker
        .prepare_session(open.id, false, Duration::ZERO)
        .expect("one command prepares again");
    assert!(worktree.join("node_modules/.modules.yaml").is_file());
    assert!(
        std::fs::symlink_metadata(worktree.join("apps/a/node_modules/d")).is_ok(),
        "the member comes back with the root install"
    );
    assert!(worktree.join("tools/.venv/pyvenv.cfg").is_file());
    assert_eq!(
        broker.preparation_status(open.id).unwrap().state,
        crate::PreparationState::Current
    );
    crate::session_holder::set_process_use_snapshot_for_tests(None);
}

/// An open session idle past `idle_strip_after_hours` with no process in
/// its checkout has its regenerable directories stripped once, its
/// preparation marked stale and one note left; it is not stripped again
/// until new activity, a process inside keeps it, and `0` turns it off.
#[test]
fn an_idle_open_session_is_stripped_once_per_stretch_of_inactivity() {
    let (_owner, _storage, mut broker) = fixture();
    exclude_node_modules(&broker);
    std::fs::write(
        broker.main_root().join(".git/info/exclude"),
        "node_modules/\ntarget/\n",
    )
    .unwrap();
    let open = broker.start_worktree("idle open session", None).unwrap();
    let worktree = PathBuf::from(&open.worktree_path);
    // A repository that declares its preparation (one command rebuilds).
    std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
    std::fs::write(
        worktree.join(".aethyme/prepare.toml"),
        "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
             required_for_hooks = false\n",
    )
    .unwrap();
    let populate = |worktree: &Path| {
        std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
        std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
        std::fs::write(
            worktree.join("node_modules/.modules.yaml"),
            "layoutVersion: 5\n",
        )
        .unwrap();
    };
    populate(&worktree);
    let idle_since = |broker: &mut crate::Broker, hours: i64, offset_ms: i64| {
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![
                    crate::clock::epoch_ms() - hours * 3_600_000 - offset_ms,
                    open.id
                ],
            )
            .unwrap();
    };
    // Nobody touched the checkout's files for hours (the moves and the
    // notice themselves update the checkout directory's time).
    let age_files = |worktree: &Path| {
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 3_600);
        let admin = PathBuf::from(git(worktree, &["rev-parse", "--absolute-git-dir"]).trim());
        let mut paths = vec![
            admin.join("index"),
            admin.join("HEAD"),
            admin.join("logs/HEAD"),
            worktree.to_path_buf(),
            worktree.join("node_modules"),
            worktree.join("node_modules/.modules.yaml"),
        ];
        for name in git(worktree, &["ls-tree", "-d", "--name-only", "HEAD"]).lines() {
            paths.push(worktree.join(name));
        }
        for path in paths.iter().filter(|path| path.exists()) {
            std::fs::File::open(path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
    };
    let pass_with = |broker: &mut crate::Broker, age: bool, stale_snapshot: bool| {
        if age {
            age_files(&worktree);
        }
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        if stale_snapshot {
            run.process_use().unwrap();
            run.age_process_use_for_test(Duration::from_secs(600));
        }
        broker.strip_idle_open_checkouts(&mut run, far, 100)
    };
    let pass = |broker: &mut crate::Broker| pass_with(broker, true, false);

    // Not idle long enough.
    idle_since(&mut broker, 1, 0);
    assert_eq!(pass(&mut broker).strip.checkouts_stripped, 0);
    assert!(worktree.join("node_modules").exists());

    // A process inside keeps it.
    idle_since(&mut broker, 5, 0);
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
            pid: std::process::id(),
            command: "node".into(),
            descriptor: "cwd".into(),
            file_type: Some("DIR".into()),
            path: std::fs::canonicalize(&worktree).unwrap(),
        }]),
    ));
    let kept = pass(&mut broker);
    assert_eq!(
        kept.strip.refused.get("process_using_checkout"),
        Some(&1),
        "{kept:#?}"
    );
    assert!(worktree.join("node_modules").exists());
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));

    // Idle by session activity, but `HEAD` was just rewritten (a
    // checkout by an agent working by absolute paths): not idle. A
    // commit's reflog is covered in strip_idle's own tests with real Git.
    let head =
        PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]).trim()).join("HEAD");
    age_files(&worktree);
    std::fs::File::open(&head)
        .unwrap()
        .set_modified(std::time::SystemTime::now())
        .unwrap();
    let recent = pass_with(&mut broker, false, false);
    assert_eq!(recent.kept_recent_files, 1, "{recent:#?}");
    assert_eq!(
        recent.strip.refused.get("recent_file_activity"),
        Some(&1),
        "{recent:#?}"
    );
    assert!(worktree.join("node_modules").exists());
    // The refusal is remembered for a while; new session activity
    // arms the next checks.
    idle_since(&mut broker, 5, 1);

    // A preparation running (its shared lock on the checkout): skipped,
    // not remembered as handled.
    {
        let crate::file_lock::artifact_use::ArtifactUseScopeAdmission::Admitted(_preparing) =
            crate::file_lock::artifact_use::begin_artifact_use_scope(broker.main_root(), &worktree)
                .unwrap()
        else {
            panic!("artifact-use scope admitted");
        };
        let busy = pass(&mut broker);
        assert_eq!(
            busy.strip.refused.get("checkout_busy"),
            Some(&1),
            "{busy:#?}"
        );
        assert!(worktree.join("node_modules").exists());
    }

    // A marker whose producer still runs keeps the checkout as
    // `checkout_marker_live`; one left by a producer that is gone (a
    // killed guarded command) does not keep it: the strip below goes
    // through with it still in place.
    let mut running = {
        use std::os::unix::process::CommandExt;
        std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap()
    };
    let running_pid = i32::try_from(running.id()).unwrap();
    let live = crate::file_lock::artifact_use::write_running_marker_for_test(
        broker.main_root(),
        &worktree,
        "live-producer",
        Some(
            crate::file_lock::artifact_use::ProcessStartIdentity::capture(running_pid, running_pid)
                .unwrap(),
        ),
    )
    .unwrap();
    let kept = pass(&mut broker);
    running.kill().unwrap();
    running.wait().unwrap();
    assert_eq!(
        kept.strip.refused.get("checkout_marker_live"),
        Some(&1),
        "{kept:#?}"
    );
    assert!(worktree.join("node_modules").exists());
    std::fs::remove_file(&live).unwrap();
    {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        let identity =
            crate::file_lock::artifact_use::ProcessStartIdentity::capture(pid, pid).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !crate::gates::gate_process_group_absent(pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        crate::file_lock::artifact_use::write_running_marker_for_test(
            broker.main_root(),
            &worktree,
            "exited-producer",
            Some(identity),
        )
        .unwrap();
    }

    // The run's observation is minutes old: a fresh one is taken under
    // the claim, and a process it sees keeps the checkout.
    crate::session_holder::queue_process_use_snapshots_for_tests(
        vec![
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "node".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: std::fs::canonicalize(&worktree).unwrap(),
            }]),
        ],
        false,
    );
    let fresh = pass_with(&mut broker, true, true);
    assert_eq!(
        fresh.strip.refused.get("process_using_checkout"),
        Some(&1),
        "{fresh:#?}"
    );
    assert!(worktree.join("node_modules").exists());

    // A catalogued directory no step declares (`target`) is kept.
    std::fs::create_dir_all(worktree.join("target/debug")).unwrap();
    std::fs::write(
        worktree.join("target/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();

    let stripped = pass(&mut broker);

    assert_eq!(stripped.strip.checkouts_stripped, 1, "{stripped:#?}");
    assert_eq!(stripped.noted, 1, "{stripped:#?}");
    assert!(!worktree.join("node_modules").exists());
    assert_eq!(stripped.kept_not_declared, 1, "{stripped:#?}");
    assert!(
        worktree.join("target/CACHEDIR.TAG").exists(),
        "not a declared output: kept"
    );
    assert!(worktree.join("base.txt").exists(), "tracked content stays");
    assert!(
        broker
            .main_root()
            .join(format!(
                ".aethyme/run/preparation/session-{}.stripped",
                open.id
            ))
            .exists(),
        "its preparation reads stale"
    );
    let notes = broker.store_ref().unread_automation_notes(open.id).unwrap();
    assert!(
        notes
            .iter()
            .any(|note| note.message.contains("submit prepare")),
        "{notes:?}"
    );
    // The loud signal: the notice agents read first, outside Git's view,
    // and the same next action from the broker.
    let notice = worktree.join(crate::merge::ACTION_REQUIRED_RELPATH);
    let text = std::fs::read_to_string(&notice).unwrap();
    assert!(text.contains("node_modules"), "{text}");
    assert!(
        text.contains(&format!(
            "aethyme broker submit prepare --session {}",
            open.id
        )),
        "{text}"
    );
    assert!(
        git(&worktree, &["status", "--porcelain"]).trim().is_empty(),
        "the notice never shows in git status"
    );
    let blocker = broker
        .session_action_required_blocker(open.id)
        .unwrap()
        .expect("the notice is a blocker");
    assert_eq!(
        blocker.clear,
        format!("aethyme broker submit prepare --session {}", open.id)
    );
    assert_eq!(blocker.scope, crate::BlockerScope::Session);
    // Without the notice (it could not be written: another notice, a
    // tracked or unignored path) the session still gets the blocker and
    // the status advice, both naming the command.
    let saved = std::fs::read(&notice).unwrap();
    std::fs::remove_file(&notice).unwrap();
    let blocker = broker
        .session_action_required_blocker(open.id)
        .unwrap()
        .expect("stripped and not prepared is a blocker without the notice");
    assert_eq!(blocker.scope, crate::BlockerScope::Session);
    assert_eq!(
        blocker.clear,
        format!("aethyme broker submit prepare --session {}", open.id)
    );
    let advice = broker
        .session_status_advice(open.id, crate::clock::epoch_ms())
        .unwrap();
    assert!(
        advice.iter().any(|row| row.id == "idle_strip_prepare"
            && row.commands
                == vec![format!(
                    "aethyme broker submit prepare --session {}",
                    open.id
                )]),
        "{advice:?}"
    );
    std::fs::write(&notice, saved).unwrap();
    // Prepared again (a newer preparation record): the notice clears.
    let record = broker
        .main_root()
        .join(format!(".aethyme/run/preparation/session-{}.json", open.id));
    std::fs::write(&record, "{}").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&record)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(5))
        .unwrap();
    assert!(
        broker
            .session_action_required_blocker(open.id)
            .unwrap()
            .is_none()
    );
    assert!(!notice.exists(), "the notice clears once prepared again");

    // Re-prepared while still idle, with no new activity: not again.
    populate(&worktree);
    let again = pass(&mut broker);
    assert_eq!(again.strip.checkouts_stripped, 0, "{again:#?}");
    assert_eq!(again.skipped_handled, 1, "{again:#?}");
    assert!(worktree.join("node_modules").exists());

    // A memo written under older coverage rules is set aside: the
    // session is examined once more (and stripped again), then
    // remembered under the current rules.
    broker
        .update_meta_json(
            crate::broker::strip_idle::IDLE_STRIP_RULES_KEY,
            |stored: &mut u32| *stored = crate::broker::strip_idle::IDLE_STRIP_RULES - 1,
        )
        .unwrap();
    let reexamined = pass(&mut broker);
    assert_eq!(reexamined.skipped_handled, 0, "{reexamined:#?}");
    assert_eq!(reexamined.strip.checkouts_stripped, 1, "{reexamined:#?}");
    assert_eq!(
        broker.meta_json::<u32>(crate::broker::strip_idle::IDLE_STRIP_RULES_KEY),
        crate::broker::strip_idle::IDLE_STRIP_RULES
    );
    populate(&worktree);
    let remembered = pass(&mut broker);
    assert_eq!(remembered.skipped_handled, 1, "{remembered:#?}");

    // New activity, then idle again: armed again.
    idle_since(&mut broker, 5, 1_000);
    assert_eq!(pass(&mut broker).strip.checkouts_stripped, 1);

    // `0` turns it off.
    populate(&worktree);
    idle_since(&mut broker, 5, 2_000);
    std::fs::write(
        broker.main_root().join(".aethyme/config.toml"),
        "[cleanup]\nidle_strip_after_hours = 0\n",
    )
    .unwrap();
    assert_eq!(pass(&mut broker).strip.checkouts_examined, 0);
    assert!(worktree.join("node_modules").exists());
}
