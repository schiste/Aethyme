//! A detached worker outliving its launcher.

use super::*;

const DETACHED_FIXTURE_MODE_ENV: &str = "AETHYME_TEST_DETACHED_GC_MODE";

const DETACHED_FIXTURE_ROOT_ENV: &str = "AETHYME_TEST_DETACHED_GC_ROOT";

fn detached_fixture_command(root: &Path, mode: &str) -> Command {
    let executable = std::env::current_exe().unwrap();
    assert_ne!(
        executable.file_name().and_then(|name| name.to_str()),
        Some("aethyme"),
        "the subprocess fixture must use the test harness, never the installed broker"
    );
    let mut command = Command::new(executable);
    let host_state = std::fs::read_to_string(detached_fixture_marker(root, "host-state")).unwrap();
    let host_cache = std::fs::read_to_string(detached_fixture_marker(root, "host-cache")).unwrap();
    let preparation_cache =
        std::fs::read_to_string(detached_fixture_marker(root, "preparation-cache")).unwrap();
    let root = root
        .canonicalize()
        .expect("canonicalize detached fixture root");
    command
        .args([
            "--exact",
            "gc::tests::detached_worker::detached_artifact_worker_child_fixture",
            "--nocapture",
        ])
        .env(DETACHED_FIXTURE_MODE_ENV, mode)
        .env(DETACHED_FIXTURE_ROOT_ENV, root)
        .env(ARTIFACT_SWEEP_WORKER_ENV, "1")
        .env_remove(crate::BROKER_DB_ENV)
        .env_remove("AETHYME_TEST_DB_SUFFIX")
        .env_remove("AETHYME_GATE_BROKER_DATABASES")
        .env_remove("AETHYME_PREPARATION_CACHE_ROOT")
        .env_remove("AETHYME_WORKTREE_ROOT")
        .env_remove("AETHYME_BROKER_STORAGE_CONTEXT_V1")
        .env_remove("AETHYME_BROKER_OPEN_HOST_OPERATION_DB")
        .env_remove("AETHYME_BROKER_OPEN_HOST_STATE_EXPLICIT")
        .env_remove("AETHYME_BROKER_OPEN_WORKTREE_ROOT")
        .env_remove("AETHYME_BROKER_OPEN_COLLABORATION_ROOT")
        .env_remove(crate::disk_headroom::TEST_AVAILABLE_BYTES_ENV)
        .env_remove(crate::disk_headroom::TEST_AVAILABLE_INODES_ENV)
        .env("AETHYME_HOST_STATE_DIR", host_state.trim())
        .env("AETHYME_HOST_CACHE_DIR", host_cache.trim())
        .env("AETHYME_PREPARATION_CACHE_ROOT", preparation_cache.trim())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn open_detached_fixture_broker(root: &Path) -> Broker {
    let marker_path = |name| {
        PathBuf::from(
            std::fs::read_to_string(detached_fixture_marker(root, name))
                .unwrap()
                .trim(),
        )
    };
    let state = marker_path("host-state");
    let options = crate::BrokerOpenOptions::default()
        .with_host_state_dir(&state)
        .with_host_cache_dir(marker_path("host-cache"))
        .with_preparation_cache_root(marker_path("preparation-cache"))
        .with_host_operation_database(state.join("host-operations.db"))
        .with_worktree_root(marker_path("worktree-root"))
        .with_collaboration_state(state.join("collaboration"));
    Broker::open_with_options(root, options).unwrap()
}

fn detached_fixture_store(root: &Path) -> crate::BrokerStore {
    crate::BrokerStore::open(&root.join(".aethyme/broker.db")).unwrap()
}

fn detached_fixture_namespace(root: &Path) -> String {
    let store = detached_fixture_store(root);
    let registry = store
        .meta_get("gc.artifact_sweep.v2.context_registry")
        .unwrap()
        .expect("the setup child registers its captured context");
    let namespaces: Vec<String> = serde_json::from_str(&registry).unwrap();
    assert_eq!(namespaces.len(), 1);
    namespaces[0].clone()
}

fn detached_fixture_marker(root: &Path, name: &str) -> PathBuf {
    root.join(".aethyme/test-worker").join(name)
}

fn wait_for_fixture_marker(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.is_file() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    path.is_file()
}

#[cfg(unix)]
fn fixture_process_is_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only probes whether the supplied process exists.
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// This test-harness fixture is invoked in child processes by
/// `detached_worker_survives_its_launcher_and_resumes_after_a_crash`.
/// It deliberately exercises the real advisory lock, metadata store, and
/// cache-tree remover without resolving or launching an installed broker.
// The test-only launcher holds its owned process group until the parent
// tears it down. Its grandchild worker uses the same process-group setup
// as the installed continuation command and must survive that teardown.
#[test]
#[allow(clippy::zombie_processes)]
fn detached_artifact_worker_child_fixture() {
    let Ok(mode) = std::env::var(DETACHED_FIXTURE_MODE_ENV) else {
        return;
    };
    let root = PathBuf::from(std::env::var_os(DETACHED_FIXTURE_ROOT_ENV).unwrap());
    match mode.as_str() {
        "setup" => {
            let mut broker = open_detached_fixture_broker(&root);
            broker.ensure_artifact_sweep_namespace().unwrap();
            let closed = broker.start_worktree("closed cache fixture", None).unwrap();
            let closed_worktree = PathBuf::from(&closed.worktree_path);
            std::fs::write(closed_worktree.join("landed.txt"), "landed\n").unwrap();
            git(&closed_worktree, &["add", "landed.txt"]);
            git(&closed_worktree, &["commit", "-qm", "landed"]);
            aethyme_testkit::land_as_pull_request(
                broker.main_root(),
                &closed.branch,
                aethyme_testkit::MergeStyle::MergeCommit,
            );
            assert!(
                broker
                    .finish_with_options(
                        closed.id,
                        crate::FinishOptions {
                            keep_worktree: true,
                        },
                    )
                    .unwrap()
                    .closed
            );

            let active = broker.start_worktree("active cache fixture", None).unwrap();
            let active_worktree = PathBuf::from(&active.worktree_path);
            let closed_cache = closed_worktree.join("target");
            // Flat leaves make the deliberate zero-budget crash deterministic:
            // one leaf is removed before interruption; directory descent
            // remains forbidden after the deadline has already expired.
            std::fs::create_dir_all(&closed_cache).unwrap();
            std::fs::write(
                closed_cache.join("CACHEDIR.TAG"),
                "Signature: 8a477f597d28d172\n",
            )
            .unwrap();
            for index in 0..128 {
                std::fs::write(
                    closed_cache.join(format!("entry-{index:03}")),
                    vec![b'x'; 4096],
                )
                .unwrap();
            }
            let active_cache = active_worktree.join("target");
            std::fs::create_dir_all(active_cache.join("debug")).unwrap();
            std::fs::write(
                active_cache.join("CACHEDIR.TAG"),
                "Signature: 8a477f597d28d172\n",
            )
            .unwrap();
            std::fs::write(active_cache.join("debug/keep.txt"), "live cache\n").unwrap();
            let idle = broker
                .start_worktree("idle open cache fixture", None)
                .unwrap();
            let idle_worktree = PathBuf::from(&idle.worktree_path);
            let idle_cache = idle_worktree.join("target");
            let nested = idle_cache.join("debug/incremental/hash");
            std::fs::create_dir_all(&nested).unwrap();
            std::fs::write(
                idle_cache.join("CACHEDIR.TAG"),
                "Signature: 8a477f597d28d172\n",
            )
            .unwrap();
            let old_time = SystemTime::now() - Duration::from_secs(48 * 60 * 60);
            let old_cache_paths = [
                idle_cache.clone(),
                idle_cache.join("CACHEDIR.TAG"),
                idle_cache.join("debug"),
            ];
            for path in &old_cache_paths {
                std::fs::File::open(path)
                    .unwrap()
                    .set_modified(old_time)
                    .unwrap();
            }
            std::fs::write(nested.join("fresh.bin"), b"recent deep write").unwrap();
            let quiet_since = now_ms() - 48 * 60 * 60 * 1000;
            broker
                .store()
                .connection_mut()
                .execute(
                    "UPDATE sessions SET created_at = ?2, last_activity_at = ?2 WHERE id = ?1",
                    rusqlite::params![idle.id, quiet_since],
                )
                .unwrap();
            if let Some(name) = idle_worktree.file_name() {
                for file in ["index", "HEAD"] {
                    let path = root.join(".git/worktrees").join(name).join(file);
                    if path.exists() {
                        std::fs::File::open(path)
                            .unwrap()
                            .set_modified(old_time)
                            .unwrap();
                    }
                }
            }
            for (name, value) in [
                ("closed-worktree", closed.worktree_path.as_str()),
                ("active-worktree", active.worktree_path.as_str()),
                ("idle-worktree", idle.worktree_path.as_str()),
                ("closed-branch", closed.branch.as_str()),
            ] {
                std::fs::write(detached_fixture_marker(&root, name), value).unwrap();
            }
            std::fs::write(
                detached_fixture_marker(&root, "closed-session-id"),
                closed.id.to_string(),
            )
            .unwrap();
            drop(broker);
        }
        "contend" => {
            assert!(
                try_artifact_sweep_worker_lock(&root).unwrap().is_none(),
                "a second process must not enter while the singleton lock is held"
            );
            std::fs::write(
                detached_fixture_marker(&root, "contender-blocked"),
                b"blocked",
            )
            .unwrap();
        }
        "launch-crash-child" => {
            let mut command = detached_fixture_command(&root, "crash-child");
            configure_artifact_worker_process_group(&mut command);
            let mut child = command.spawn().unwrap();
            std::fs::write(
                detached_fixture_marker(&root, "child-pid"),
                child.id().to_string(),
            )
            .unwrap();
            if !wait_for_fixture_marker(
                &detached_fixture_marker(&root, "child-ready"),
                Duration::from_secs(10),
            ) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("detached child did not acquire its worker lock");
            }
            // Keep this process, and therefore its process group, live
            // until the parent test cancels that exact owned group. If
            // the worker didn't get its own group, teardown kills it too.
            #[cfg(unix)]
            assert!(wait_for_fixture_marker(
                &detached_fixture_marker(&root, "launcher-release"),
                Duration::from_secs(20),
            ));
        }
        "crash-child" => {
            let lock = acquire_artifact_sweep_worker_lock(&root).unwrap();
            let mut broker = open_detached_fixture_broker(&root);
            std::fs::write(detached_fixture_marker(&root, "child-ready"), b"ready").unwrap();
            assert!(wait_for_fixture_marker(
                &detached_fixture_marker(&root, "parent-exited"),
                Duration::from_secs(20),
            ));

            let closed_worktree = PathBuf::from(
                std::fs::read_to_string(detached_fixture_marker(&root, "closed-worktree")).unwrap(),
            );
            let active_worktree = PathBuf::from(
                std::fs::read_to_string(detached_fixture_marker(&root, "active-worktree")).unwrap(),
            );
            let idle_worktree = PathBuf::from(
                std::fs::read_to_string(detached_fixture_marker(&root, "idle-worktree")).unwrap(),
            );
            let closed_session_id =
                std::fs::read_to_string(detached_fixture_marker(&root, "closed-session-id"))
                    .unwrap()
                    .trim()
                    .parse::<i64>()
                    .unwrap();
            let cache = closed_worktree.join("target");
            let active_cache = active_worktree.join("target");
            let idle_cache = idle_worktree.join("target");
            assert!(cache.is_dir());
            assert!(active_cache.join("debug/keep.txt").is_file());
            assert!(
                idle_cache
                    .join("debug/incremental/hash/fresh.bin")
                    .is_file()
            );
            let session = broker.store().session(closed_session_id).unwrap();
            assert!(
                broker
                    .store()
                    .cleaned_sessions()
                    .unwrap()
                    .iter()
                    .any(|closed| closed.id == closed_session_id)
            );
            assert!(broker.is_broker_owned_worktree(&session, &closed_worktree));
            let policy = load_retention_policy(broker.main_root()).unwrap();
            let mut entries_reclaimed: usize = 0;
            {
                let _interrupt_after_first_unlink =
                    ArtifactSweepTestMutationInterrupt::after_first_unlink(&cache);
                broker
                    .run_artifact_sweep_recovery_worker_loop(
                        &policy,
                        77,
                        Some(1),
                        None,
                        |broker, policy, _remaining| {
                            let result = broker.sweep_artifacts_autonomously_with_test_deadlines(
                                policy,
                                ArtifactSweepScope::AutomaticContinuation,
                                Instant::now() + Duration::from_secs(5),
                                Instant::now() + Duration::from_secs(30),
                            );
                            if let Ok((_, count)) = &result {
                                entries_reclaimed = *count;
                            }
                            result
                        },
                    )
                    .unwrap();
            }
            assert!(
                entries_reclaimed > 0,
                "the detached cache-only child must make filesystem progress"
            );
            assert_eq!(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                    .unwrap()
                    .as_deref(),
                Some("0"),
                "an incomplete worker pass must not advance the completed generation"
            );
            assert!(
                cache.is_dir(),
                "partial cache deletion must remain resumable"
            );
            let queued_after_partial = decode_interrupted_paths(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref(),
            )
            .unwrap();
            assert!(queued_after_partial.contains(&cache.to_string_lossy().into_owned()));
            assert!(active_cache.is_dir(), "a live session cache is protected");
            assert!(
                idle_cache
                    .join("debug/incremental/hash/fresh.bin")
                    .is_file(),
                "an idle open cache with a deep write stays protected"
            );

            std::fs::write(
                detached_fixture_marker(&root, "child-progress"),
                entries_reclaimed.to_string(),
            )
            .unwrap();
            drop(broker);
            drop(lock);
            // Model a process crash after durable progress was recorded.
            // The request and cursor intentionally remain outstanding.
            std::process::exit(86);
        }
        "resume-child" => {
            let lock = acquire_artifact_sweep_worker_lock(&root).unwrap();
            let mut broker = open_detached_fixture_broker(&root);
            let closed_worktree = PathBuf::from(
                std::fs::read_to_string(detached_fixture_marker(&root, "closed-worktree")).unwrap(),
            );
            let active_worktree = PathBuf::from(
                std::fs::read_to_string(detached_fixture_marker(&root, "active-worktree")).unwrap(),
            );
            let idle_worktree = PathBuf::from(
                std::fs::read_to_string(detached_fixture_marker(&root, "idle-worktree")).unwrap(),
            );
            let closed_session_id =
                std::fs::read_to_string(detached_fixture_marker(&root, "closed-session-id"))
                    .unwrap();
            let cache = closed_worktree.join("target");
            let active_cache = active_worktree.join("target");
            let idle_cache = idle_worktree.join("target");
            {
                let requested = broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                    .unwrap()
                    .unwrap();
                assert_eq!(requested, "77");
                assert_eq!(
                    broker
                        .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
                        .unwrap()
                        .as_deref(),
                    Some(closed_session_id.trim()),
                    "the restart must see the saved session cursor"
                );
                assert_eq!(
                    broker
                        .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                        .unwrap()
                        .as_deref(),
                    Some(cache.to_string_lossy().as_ref()),
                    "the restart must see the interrupted cache path"
                );
            }

            let policy = load_retention_policy(broker.main_root()).unwrap();
            let mut entries_reclaimed: usize = 0;
            broker
                .run_artifact_sweep_recovery_worker_loop(
                    &policy,
                    77,
                    None,
                    None,
                    |broker, policy, remaining| {
                        let deadline = remaining.map(|remaining| Instant::now() + remaining);
                        let result = broker.sweep_artifacts_autonomously_with_deadline(
                            policy,
                            ArtifactSweepScope::AutomaticContinuation,
                            deadline,
                        );
                        if let Ok((_, count)) = &result {
                            entries_reclaimed = entries_reclaimed.saturating_add(*count);
                        }
                        result
                    },
                )
                .unwrap();
            assert!(entries_reclaimed > 0);
            assert!(!cache.exists(), "the closed session cache is reclaimed");
            assert!(active_cache.join("debug/keep.txt").is_file());
            assert!(
                idle_cache
                    .join("debug/incremental/hash/fresh.bin")
                    .is_file(),
                "the idle open cache remains protected after recovery"
            );
            assert!(closed_worktree.is_dir(), "the retained checkout survives");
            assert!(GitRepo::discover(&closed_worktree).is_ok());
            let branch =
                std::fs::read_to_string(detached_fixture_marker(&root, "closed-branch")).unwrap();
            assert!(
                std::process::Command::new("git")
                    .args([
                        "show-ref",
                        "--verify",
                        &format!("refs/heads/{}", branch.trim()),
                    ])
                    .current_dir(&root)
                    .status()
                    .unwrap()
                    .success(),
                "cache-only continuation must preserve the closed session branch"
            );
            let requested = broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                .unwrap()
                .unwrap();
            assert_eq!(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                    .unwrap()
                    .as_deref(),
                Some(requested.as_str()),
                "the worker loop advances the generation after a complete lap"
            );
            std::fs::write(
                detached_fixture_marker(&root, "child-resumed"),
                entries_reclaimed.to_string(),
            )
            .unwrap();
            drop(broker);
            drop(lock);
        }
        other => panic!("unknown detached worker fixture mode {other:?}"),
    }
}

#[test]
fn detached_worker_survives_its_launcher_and_resumes_after_a_crash() {
    let tmp = tempfile::tempdir().unwrap();
    let root_path = tmp.path().canonicalize().unwrap();
    let root = root_path.as_path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
    git(root, &["add", "README.md", ".gitignore"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 24\nidle_session_artifact_hours = 24\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".aethyme/test-worker")).unwrap();

    let worktree_root = tempfile::tempdir().unwrap();
    let host_state = tempfile::tempdir().unwrap();
    let host_cache = tempfile::tempdir().unwrap();
    let preparation_cache = tempfile::tempdir().unwrap();
    for (name, path) in [
        ("worktree-root", worktree_root.path()),
        ("host-state", host_state.path()),
        ("host-cache", host_cache.path()),
        ("preparation-cache", preparation_cache.path()),
    ] {
        let path = path.canonicalize().unwrap();
        let path = if name == "worktree-root" {
            let selected = path.join("worktrees");
            assert!(!selected.exists());
            selected
        } else {
            path
        };
        std::fs::write(
            detached_fixture_marker(root, name),
            path.to_string_lossy().as_ref(),
        )
        .unwrap();
    }
    // Seed a valid operator-authorized journal before the fixture child
    // opens the broker in worker mode. Broker::open must return through
    // the worker-only early exit without resuming or rewriting it.
    let journal_path = root.join(".aethyme/gc-journal.json");
    let journal_before = {
        let mut broker = open_detached_fixture_broker(root);
        let journal = GcJournal::from(broker.gc_plan().unwrap());
        write_journal(&journal_path, &journal).unwrap();
        std::fs::read(&journal_path).unwrap()
    };
    let setup = detached_fixture_command(root, "setup").status().unwrap();
    assert!(setup.success());
    assert_eq!(
        std::fs::read(&journal_path).unwrap(),
        journal_before,
        "Broker::open in detached worker mode must leave operator GC journals untouched"
    );
    let closed_worktree = PathBuf::from(
        std::fs::read_to_string(detached_fixture_marker(root, "closed-worktree")).unwrap(),
    );
    let active_worktree = PathBuf::from(
        std::fs::read_to_string(detached_fixture_marker(root, "active-worktree")).unwrap(),
    );
    let closed_cache = closed_worktree.join("target");
    let active_cache = active_worktree.join("target");

    {
        let namespace = detached_fixture_namespace(root);
        let store = detached_fixture_store(root);
        store
            .meta_set(
                &scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY),
                "77",
            )
            .unwrap();
        store
            .meta_set(
                &scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY),
                "0",
            )
            .unwrap();
        store
            .meta_set(
                &scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_CURSOR_KEY),
                "0",
            )
            .unwrap();
        store
            .meta_set(
                &scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_PROGRESS_KEY),
                "1",
            )
            .unwrap();
        store
            .meta_set(
                &scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_INTERRUPTED_KEY),
                "",
            )
            .unwrap();
    }
    let cache_entries_before = std::fs::read_dir(&closed_cache).unwrap().count();

    // Hold the OS lock in this process and prove a separate test-binary
    // process cannot enter its cache-only section.
    let held_lock = acquire_artifact_sweep_worker_lock(root).unwrap();
    let contender = detached_fixture_command(root, "contend").status().unwrap();
    assert!(contender.success());
    assert_eq!(
        std::fs::read(detached_fixture_marker(root, "contender-blocked")).unwrap(),
        b"blocked"
    );
    assert_eq!(
        std::fs::read_dir(&closed_cache).unwrap().count(),
        cache_entries_before
    );
    drop(held_lock);

    // Run the worker launcher as a supervised user command. The real
    // cleanup watcher tears down that owned group after the command and
    // supervisor exit; the worker must use the production process-group
    // configuration to survive it.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let executable = std::env::current_exe().unwrap();
        let command_text = "exec \"$AETHYME_TEST_DETACHED_GC_EXECUTABLE\" --exact gc::tests::detached_worker::detached_artifact_worker_child_fixture --nocapture --quiet";
        let log_path = root.join(".aethyme/test-worker/agent-supervisor.log");
        let log = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(log_path)
            .unwrap();
        let (mut supervisor_command, nonce) =
            crate::agent_supervisor::process(command_text, root, &log, None).unwrap();
        supervisor_command
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .env(DETACHED_FIXTURE_MODE_ENV, "launch-crash-child")
            .env(DETACHED_FIXTURE_ROOT_ENV, root)
            .env("AETHYME_TEST_DETACHED_GC_EXECUTABLE", executable)
            .process_group(0);
        let mut supervisor = supervisor_command.spawn().unwrap();
        let supervisor_group = i32::try_from(supervisor.id()).unwrap();
        crate::agent_supervisor::await_ready(supervisor.stdout.as_mut().unwrap(), &nonce).unwrap();
        supervisor.stdout.take();
        writeln!(
            supervisor.stdin.take().unwrap(),
            "{}",
            crate::agent_supervisor::GO
        )
        .unwrap();
        assert!(wait_for_fixture_marker(
            &detached_fixture_marker(root, "child-ready"),
            Duration::from_secs(10),
        ));
        std::fs::write(
            detached_fixture_marker(root, "launcher-release"),
            b"release",
        )
        .unwrap();
        assert!(supervisor.wait().unwrap().success());
        let group_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            // SAFETY: signal zero only probes the captured positive child
            // process-group ID and never delivers a signal after its leader
            // is reaped. ESRCH proves teardown; EPERM (on macOS, a group
            // whose last member is still exiting or a zombie) and EINTR
            // prove nothing and are polled until the deadline; other
            // errors refuse.
            let result = unsafe { libc::kill(-supervisor_group, 0) };
            if result == -1 {
                let error = std::io::Error::last_os_error();
                match error.raw_os_error() {
                    Some(libc::ESRCH) => break,
                    Some(libc::EINTR | libc::EPERM) => {}
                    _ => panic!("could not prove supervisor group teardown: {error}"),
                }
            }
            assert!(
                Instant::now() < group_deadline,
                "supervisor process group remained after its cleanup watcher completed"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    #[cfg(not(unix))]
    {
        let launcher = detached_fixture_command(root, "launch-crash-child")
            .status()
            .unwrap();
        assert!(launcher.success());
    }
    std::fs::write(detached_fixture_marker(root, "parent-exited"), b"exited").unwrap();
    assert!(wait_for_fixture_marker(
        &detached_fixture_marker(root, "child-progress"),
        Duration::from_secs(10),
    ));
    assert!(wait_for_fixture_marker(
        &detached_fixture_marker(root, "child-pid"),
        Duration::from_secs(1),
    ));
    #[cfg(unix)]
    let child_pid = std::fs::read_to_string(detached_fixture_marker(root, "child-pid"))
        .unwrap()
        .parse::<u32>()
        .unwrap();

    // The crash marker is only written after SQLite progress is durable;
    // wait for the child's advisory lock to be released before restart.
    let lock_deadline = Instant::now() + Duration::from_secs(10);
    let released_lock = loop {
        if Instant::now() >= lock_deadline {
            panic!("crashed worker did not release its singleton lock");
        }
        match try_artifact_sweep_worker_lock(root).unwrap() {
            Some(lock) => break lock,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    drop(released_lock);
    #[cfg(unix)]
    {
        let exit_deadline = Instant::now() + Duration::from_secs(5);
        while fixture_process_is_alive(child_pid) && Instant::now() < exit_deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !fixture_process_is_alive(child_pid),
            "the interrupted worker must exit instead of remaining detached forever"
        );
    }
    let partially_remaining = std::fs::read_dir(&closed_cache).unwrap().count();
    assert!(partially_remaining < cache_entries_before && partially_remaining > 0);
    assert!(active_cache.join("debug/keep.txt").is_file());
    {
        let namespace = detached_fixture_namespace(root);
        let store = detached_fixture_store(root);
        assert_eq!(
            store
                .meta_get(&scoped_artifact_sweep_key(
                    &namespace,
                    ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY,
                ))
                .unwrap()
                .as_deref(),
            Some("77")
        );
        assert_eq!(
            store
                .meta_get(&scoped_artifact_sweep_key(
                    &namespace,
                    ARTIFACT_SWEEP_CURSOR_KEY
                ))
                .unwrap()
                .as_deref(),
            Some(
                std::fs::read_to_string(detached_fixture_marker(root, "closed-session-id",))
                    .unwrap()
                    .trim()
            )
        );
        assert_eq!(
            store
                .meta_get(&scoped_artifact_sweep_key(
                    &namespace,
                    ARTIFACT_SWEEP_INTERRUPTED_KEY,
                ))
                .unwrap()
                .as_deref(),
            Some(closed_cache.to_string_lossy().as_ref())
        );
    }

    let resumed = detached_fixture_command(root, "resume-child")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(
        resumed.status.success(),
        "resume child failed with status {:?}: stdout={} stderr={}",
        resumed.status.code(),
        String::from_utf8_lossy(&resumed.stdout),
        String::from_utf8_lossy(&resumed.stderr),
    );
    assert!(detached_fixture_marker(root, "child-resumed").is_file());
    assert!(!closed_cache.exists());
    assert!(active_cache.join("debug/keep.txt").is_file());
    assert!(closed_worktree.is_dir());
    assert!(GitRepo::discover(&closed_worktree).is_ok());
    assert!(root.join("README.md").is_file());
    assert!(root.join(".git/HEAD").is_file());
    let namespace = detached_fixture_namespace(root);
    let store = detached_fixture_store(root);
    assert_eq!(
        store
            .meta_get(&scoped_artifact_sweep_key(
                &namespace,
                ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY,
            ))
            .unwrap()
            .as_deref(),
        Some("77"),
        "the request is durable history; completion advances separately"
    );
    assert_eq!(
        store
            .meta_get(&scoped_artifact_sweep_key(
                &namespace,
                ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY,
            ))
            .unwrap()
            .as_deref(),
        Some("77")
    );
    assert_eq!(
        store
            .meta_get(&scoped_artifact_sweep_key(
                &namespace,
                ARTIFACT_SWEEP_CURSOR_KEY
            ))
            .unwrap()
            .as_deref(),
        Some("0")
    );
    assert_eq!(
        store
            .meta_get(&scoped_artifact_sweep_key(
                &namespace,
                ARTIFACT_SWEEP_INTERRUPTED_KEY,
            ))
            .unwrap()
            .as_deref(),
        Some("")
    );
}
