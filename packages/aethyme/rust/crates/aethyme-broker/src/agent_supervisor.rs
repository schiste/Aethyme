//! Private subprocess protocol for bounded agent logs. This is transport, not
//! an authorization boundary: the operator already controls the agent command.

use std::io;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

mod await_clock;
mod await_ready;
mod cleanup;
mod launch;
mod process;
mod run;

#[cfg(unix)]
use await_clock::await_ready_with_clock;
#[cfg(unix)]
pub(crate) use await_ready::await_ready;
#[cfg(not(unix))]
pub(crate) use await_ready::await_ready;
#[cfg(all(unix, test))]
use await_ready::await_ready_with_wait;
#[cfg(unix)]
use cleanup::cleanup_watcher;
#[cfg(unix)]
use cleanup::start_cleanup_watcher;
#[cfg(unix)]
pub(crate) use cleanup::start_cleanup_watcher_for_inline;
#[cfg(unix)]
use cleanup::stop_direct_child;
#[cfg(unix)]
use launch::Launch;
pub use launch::dispatch;
pub(crate) use launch::ensure_supported;
pub(crate) use launch::resolve_executable;
#[cfg(unix)]
pub(crate) use process::process;
#[cfg(not(unix))]
pub(crate) use process::process;
#[cfg(unix)]
use run::run;

const FLAG: &str = "--aethyme-agent-supervisor-v1";

#[cfg(unix)]
const CLEANUP_FLAG: &str = "--aethyme-agent-supervisor-cleanup-v1";

#[cfg(unix)]
const MAX_PAYLOAD_BYTES: usize = 64 * 1024;

pub(crate) const GO: &str = "AETHYME_START_AGENT_V1";

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn supervisor_child_fixture() {
        let Ok(payload) = std::env::var("AETHYME_TEST_AGENT_SUPERVISOR_PAYLOAD") else {
            return;
        };
        std::process::exit(super::run(&payload).unwrap_or(125).into());
    }

    #[test]
    fn explicit_executable_is_exact_and_rejects_missing_directory_or_nonexecutable() {
        use std::os::unix::fs::PermissionsExt as _;
        let owner = tempfile::tempdir().unwrap();
        let absent = owner.path().join("missing");
        assert!(super::resolve_executable(Some(&absent)).is_err());
        assert!(super::resolve_executable(Some(owner.path())).is_err());
        let file = owner.path().join("supervisor");
        std::fs::write(&file, b"unused executable fixture").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(super::resolve_executable(Some(&file)).is_err());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        let link = owner.path().join("selected");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(
            super::resolve_executable(Some(&link)).unwrap(),
            file.canonicalize().unwrap()
        );
        assert_eq!(
            super::resolve_executable(None).unwrap(),
            std::env::current_exe().unwrap().canonicalize().unwrap()
        );
    }

    #[test]
    fn reserved_protocol_never_routes_malformed_invocations() {
        assert_eq!(
            super::dispatch(&["--aethyme-agent-supervisor-v9".into()]),
            Some(125)
        );
        assert_eq!(super::dispatch(&[super::FLAG.into()]), Some(125));
        assert_eq!(
            super::dispatch(&[super::FLAG.into(), "{}".into()]),
            Some(125)
        );
        assert_eq!(super::dispatch(&["status".into()]), None);
    }

    #[test]
    fn cleanup_child_fixture() {
        let Ok(parent) = std::env::var("AETHYME_TEST_AGENT_CLEANUP_PARENT") else {
            return;
        };
        std::process::exit(super::cleanup_watcher(&parent).unwrap_or(125).into());
    }

    #[test]
    fn readiness_accepts_a_slow_supervisor() {
        use std::process::{Command, Stdio};

        let mut child = Command::new("sh")
            .args(["-c", "sleep 6; printf 'AETHYME_AGENT_READY slow\\n'"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let result = super::await_ready(child.stdout.as_mut().unwrap(), "slow");
        let status = child.wait().unwrap();
        assert!(status.success());
        result.unwrap();
    }

    #[test]
    fn validation_progress_gives_cleanup_its_own_bounded_wait() {
        struct PhasedReader {
            first: std::io::Cursor<Vec<u8>>,
            second: std::io::Cursor<Vec<u8>>,
            blocked: bool,
        }
        impl std::io::Read for PhasedReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.first.read(buf)?;
                if n != 0 {
                    return Ok(n);
                }
                if !self.blocked {
                    self.blocked = true;
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
                self.second.read(buf)
            }
        }
        let progress = "AETHYME_AGENT_VALIDATED test";
        let ready = "AETHYME_AGENT_READY test";
        let mut reader = PhasedReader {
            first: std::io::Cursor::new(format!("{progress}\n").into_bytes()),
            second: std::io::Cursor::new(format!("{ready}\n").into_bytes()),
            blocked: false,
        };
        let start = std::time::Instant::now();
        let elapsed = std::cell::Cell::new(std::time::Duration::ZERO);
        super::await_ready_with_clock(
            &mut reader,
            ready,
            start + std::time::Duration::from_millis(500),
            Some((progress, std::time::Duration::from_secs(3))),
            || elapsed.set(std::time::Duration::from_millis(600)),
            || start + elapsed.get(),
        )
        .unwrap();

        let mut expired_reader = PhasedReader {
            first: std::io::Cursor::new(format!("{progress}\n").into_bytes()),
            second: std::io::Cursor::new(format!("{ready}\n").into_bytes()),
            blocked: false,
        };
        elapsed.set(std::time::Duration::ZERO);
        let error = super::await_ready_with_clock(
            &mut expired_reader,
            ready,
            start + std::time::Duration::from_millis(500),
            Some((progress, std::time::Duration::from_secs(3))),
            || elapsed.set(std::time::Duration::from_secs(4)),
            || start + elapsed.get(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }

    #[test]
    fn readiness_does_not_wait_between_already_available_bytes() {
        struct OneByteReader {
            bytes: Vec<u8>,
            offset: usize,
        }

        impl std::io::Read for OneByteReader {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if self.offset == self.bytes.len() {
                    return Ok(0);
                }
                buffer[0] = self.bytes[self.offset];
                self.offset += 1;
                Ok(1)
            }
        }

        let expected = "AETHYME_AGENT_READY cleanup-burst";
        let mut reader = OneByteReader {
            bytes: format!("{expected}\n").into_bytes(),
            offset: 0,
        };
        let mut waits = 0;

        super::await_ready_with_wait(
            &mut reader,
            expected,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            || waits += 1,
        )
        .unwrap();

        assert_eq!(waits, 0, "readiness bytes already available must not sleep");
    }

    #[test]
    fn readiness_waits_only_after_would_block_then_reads_ready_frame() {
        struct WouldBlockOnceReader {
            block_once: bool,
            bytes: Vec<u8>,
            offset: usize,
        }

        impl std::io::Read for WouldBlockOnceReader {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if self.block_once {
                    self.block_once = false;
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
                if self.offset == self.bytes.len() {
                    return Ok(0);
                }
                buffer[0] = self.bytes[self.offset];
                self.offset += 1;
                Ok(1)
            }
        }

        let expected = "AETHYME_AGENT_READY cleanup-after-would-block";
        let mut reader = WouldBlockOnceReader {
            block_once: true,
            bytes: format!("{expected}\n").into_bytes(),
            offset: 0,
        };
        let mut waits = 0;

        super::await_ready_with_wait(
            &mut reader,
            expected,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            || waits += 1,
        )
        .unwrap();

        assert_eq!(waits, 1, "only the initial WouldBlock should wait");
    }

    #[test]
    fn readiness_expired_deadline_does_not_wait_after_would_block() {
        struct WouldBlockReader;

        impl std::io::Read for WouldBlockReader {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::WouldBlock.into())
            }
        }

        let mut reader = WouldBlockReader;
        let mut waits = 0;
        let error = super::await_ready_with_wait(
            &mut reader,
            "AETHYME_AGENT_READY cleanup-expired",
            std::time::Instant::now() - std::time::Duration::from_secs(1),
            || waits += 1,
        )
        .unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert_eq!(waits, 0, "an expired deadline must not invoke the wait");
    }

    fn initialized_repo(path: &std::path::Path) {
        std::fs::create_dir_all(path).unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-qm",
                "initial",
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(path)
                    .status()
                    .unwrap()
                    .success()
            );
        }
    }

    fn spawn(command: &str, repo: &std::path::Path, log: &std::path::Path) -> std::process::Child {
        spawn_configured(command, repo, log, false, None)
    }

    fn spawn_configured(
        command: &str,
        repo: &std::path::Path,
        log: &std::path::Path,
        inject_failure: bool,
        cleanup_hold: Option<&std::path::Path>,
    ) -> std::process::Child {
        use std::os::unix::process::CommandExt as _;
        let log = std::fs::File::create(log).unwrap();
        let (mut process, nonce) = super::process(command, repo, &log, None).unwrap();
        process
            .current_dir(repo)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(log)
            .env_remove("AETHYME_BROKER_STORAGE_CONTEXT_V1")
            .process_group(0);
        process.env_remove("AETHYME_TEST_AGENT_CLEANUP_HOLD");
        if let Some(path) = cleanup_hold {
            process.env("AETHYME_TEST_AGENT_CLEANUP_HOLD", path);
        }
        process.env_remove("AETHYME_TEST_AGENT_DRAIN_FAILURE");
        if inject_failure {
            process.env("AETHYME_TEST_AGENT_DRAIN_FAILURE", "1");
        }
        let mut child = process.spawn().unwrap();
        let result = super::await_ready(child.stdout.as_mut().unwrap(), &nonce);
        if let Err(error) = result {
            crate::warn_unrecorded("stop failed fixture supervisor", child.kill());
            crate::warn_unrecorded("reap failed fixture supervisor", child.wait());
            panic!("fixture supervisor readiness: {error}");
        }
        child.stdout.take();
        child
    }

    fn release(child: &mut std::process::Child) {
        use std::io::Write as _;
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", super::GO).unwrap();
    }

    fn wait(child: &mut std::process::Child) -> std::process::ExitStatus {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                return status;
            }
            if std::time::Instant::now() > deadline {
                // SAFETY: this test owns the live, unreaped group leader.
                unsafe {
                    libc::killpg(child.id() as i32, libc::SIGKILL);
                }
                crate::warn_unrecorded("reap timed-out fixture supervisor", child.wait());
                panic!("fixture supervisor timed out");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn flood_from_both_streams_is_capped_and_keeps_tail_and_exit_code() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        initialized_repo(&repo);
        let log = temp.path().join("agent.log");
        let mut child = spawn(
            "dd if=/dev/zero bs=1048576 count=20 2>/dev/null; dd if=/dev/zero bs=1048576 count=20 1>&2 2>/dev/null; printf FINAL-AGENT-TAIL; exit 7",
            &repo,
            &log,
        );
        let initial = std::fs::read(&log).unwrap();
        assert!(
            initial
                .windows(b"initially INCOMPLETE".len())
                .any(|w| w == b"initially INCOMPLETE")
        );
        release(&mut child);
        assert_eq!(wait(&mut child).code(), Some(7));
        let bytes = std::fs::read(&log).unwrap();
        assert!(bytes.len() as u64 <= crate::gates::bounded_log::AGENT_LOG_MAX_BYTES);
        assert!(
            bytes
                .windows(b"agent output capture truncated".len())
                .any(|w| w == b"agent output capture truncated")
        );
        assert!(
            bytes
                .windows(b"FINAL-AGENT-TAIL".len())
                .any(|w| w == b"FINAL-AGENT-TAIL")
        );
        assert!(
            bytes
                .windows(b"observed 41943056 bytes".len())
                .any(|w| w == b"observed 41943056 bytes"),
            "both complete 20 MiB streams must be drained"
        );
        assert!(bytes.ends_with(b"aethyme: agent capture COMPLETE\n"));
    }

    #[test]
    fn eof_before_go_never_executes_user_command() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        initialized_repo(&repo);
        let log = temp.path().join("agent.log");
        let mut child = spawn("printf forbidden > must-not-run", &repo, &log);
        child.stdin.take();
        assert_eq!(wait(&mut child).code(), Some(125));
        assert!(!repo.join("must-not-run").exists());
        assert!(
            !std::fs::read(&log)
                .unwrap()
                .ends_with(b"aethyme: agent capture COMPLETE\n")
        );
    }

    #[test]
    fn killed_supervisor_retains_initial_incomplete_record() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        initialized_repo(&repo);
        let log = temp.path().join("agent.log");
        let mut child = spawn("printf forbidden > must-not-run", &repo, &log);
        child.kill().unwrap();
        wait(&mut child);
        assert!(!repo.join("must-not-run").exists());
        let bytes = std::fs::read(&log).unwrap();
        assert!(
            bytes
                .windows(b"initially INCOMPLETE".len())
                .any(|w| w == b"initially INCOMPLETE")
        );
        assert!(!bytes.ends_with(b"aethyme: agent capture COMPLETE\n"));
    }

    #[test]
    fn descendant_held_pipes_finish_with_incomplete_capture() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        initialized_repo(&repo);
        let log = temp.path().join("agent.log");
        let mut child = spawn("sleep 4 & printf leader-finished", &repo, &log);
        release(&mut child);
        assert!(wait(&mut child).success());
        let bytes = std::fs::read(&log).unwrap();
        assert!(
            bytes.ends_with(
                b"aethyme: agent capture INCOMPLETE (pipe, process or storage failure)\n"
            )
        );
    }

    #[test]
    fn launcher_child_fixture() {
        let Ok(root) = std::env::var("AETHYME_TEST_AGENT_LAUNCHER_ROOT") else {
            return;
        };
        let root = std::path::Path::new(&root);
        let mut child = spawn(
            "sleep 1; printf AFTER-LAUNCHER-EXIT",
            &root.join("repo"),
            &root.join("agent.log"),
        );
        release(&mut child);
        // Deliberate parent process exit: no collector lives in this process.
        std::process::exit(0);
    }

    #[test]
    fn capture_continues_after_launcher_process_exit() {
        let temp = tempfile::tempdir().unwrap();
        initialized_repo(&temp.path().join("repo"));
        assert!(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "agent_supervisor::tests::launcher_child_fixture",
                    "--nocapture",
                    "--quiet"
                ])
                .env("AETHYME_TEST_AGENT_LAUNCHER_ROOT", temp.path())
                .status()
                .unwrap()
                .success()
        );
        let log = temp.path().join("agent.log");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let bytes = std::fs::read(&log).unwrap();
            if bytes.ends_with(b"aethyme: agent capture COMPLETE\n") {
                assert!(
                    bytes
                        .windows(b"AFTER-LAUNCHER-EXIT".len())
                        .any(|w| w == b"AFTER-LAUNCHER-EXIT")
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "detached capture did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn assert_writer_stops(repo: &std::path::Path) {
        // The cleanup watcher runs after the tracked supervisor's actual death.
        // Allow its cooperative scheduling interval, then prove no more writes.
        std::thread::sleep(std::time::Duration::from_millis(250));
        let path = repo.join("background-writes");
        let before = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let after = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        assert_eq!(
            before, after,
            "same-group descendant kept writing after cleanup"
        );
    }

    #[test]
    fn closed_pipe_background_writer_stops_after_supervisor_exit() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        initialized_repo(&repo);
        // A failed cleanup guard must still leave a finite, fixture-owned
        // writer: teardown removes its stop sentinel on panic. The write cap
        // also bounds output if the test runner itself is killed.
        std::fs::write(repo.join("writer-alive"), b"fixture-owned writer lifetime").unwrap();
        let log = temp.path().join("agent.log");
        let mut child = spawn(
            "sh -c 'n=0; while [ -f writer-alive ] && [ $n -lt 3000 ]; do printf x >> background-writes; n=$((n + 1)); sleep 0.02; done' >/dev/null 2>&1 & sleep 0.15; printf foreground-done",
            &repo,
            &log,
        );
        release(&mut child);
        assert!(wait(&mut child).success());
        assert!(
            std::fs::metadata(repo.join("background-writes"))
                .unwrap()
                .len()
                > 0
        );
        assert_writer_stops(&repo);
    }

    #[test]
    fn drainer_failure_stops_running_command_and_its_background_writer() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        initialized_repo(&repo);
        // A failed cleanup guard must still leave a finite, fixture-owned
        // writer: teardown removes its stop sentinel on panic. The write cap
        // also bounds output if the test runner itself is killed.
        std::fs::write(repo.join("writer-alive"), b"fixture-owned writer lifetime").unwrap();
        let log = temp.path().join("agent.log");
        let mut child = spawn_configured(
            "n=0; while [ -f writer-alive ] && [ $n -lt 3000 ]; do printf x >> background-writes; n=$((n + 1)); sleep 0.02; done",
            &repo,
            &log,
            true,
            None,
        );
        let started = std::time::Instant::now();
        release(&mut child);
        assert_eq!(wait(&mut child).code(), Some(125));
        assert!(started.elapsed() < std::time::Duration::from_secs(8));
        let bytes = std::fs::read(&log).unwrap();
        assert!(
            bytes.ends_with(
                b"aethyme: agent capture INCOMPLETE (pipe, process or storage failure)\n"
            )
        );
        assert_writer_stops(&repo);
    }

    #[test]
    fn session_remains_live_until_the_cleanup_group_is_gone() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        initialized_repo(&repo);
        // A failed cleanup guard must still leave a finite, fixture-owned
        // writer: teardown removes its stop sentinel on panic. The write cap
        // also bounds output if the test runner itself is killed.
        std::fs::write(repo.join("writer-alive"), b"fixture-owned writer lifetime").unwrap();
        let log = temp.path().join("agent.log");
        let hold = temp.path().join("hold-cleanup");
        std::fs::write(&hold, b"test-owned barrier").unwrap();
        let mut child = spawn_configured(
            "sh -c 'n=0; while [ -f writer-alive ] && [ $n -lt 3000 ]; do printf x >> background-writes; n=$((n + 1)); sleep 0.02; done' >/dev/null 2>&1 & sleep 0.15",
            &repo,
            &log,
            false,
            Some(&hold),
        );
        let group = child.id() as i64;
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repo).unwrap();
        let session = broker
            .store()
            .register_session(&crate::types::NewSession {
                worktree_path: repo.to_string_lossy().into_owned(),
                branch: "main".into(),
                origin: crate::types::SessionOrigin::Spawned,
                task: Some("supervisor cleanup liveness".into()),
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: Some(group),
                command: Some("test-owned background writer".into()),
                log_path: Some(log.to_string_lossy().into_owned()),
                agent_identity: None,
            })
            .unwrap();
        release(&mut child);
        assert!(wait(&mut child).success());
        assert!(
            !crate::broker::pid_alive(group),
            "tracked supervisor was reaped"
        );
        assert!(
            crate::broker::session_pid_alive(group),
            "cleanup watcher and descendants must protect the session"
        );
        // Exercise both production session consumers while only the cleanup
        // watcher and writer remain. Neither may grant cleanup candidacy.
        for views in [
            broker.agents_snapshot(i64::MAX).unwrap(),
            broker.agents(i64::MAX).unwrap(),
        ] {
            let view = views
                .iter()
                .find(|view| view.session.id == session.id)
                .unwrap();
            assert_eq!(view.pid_alive, Some(true));
            assert!(!view.derived_status.is_closed());
        }
        assert!(
            !broker
                .store()
                .session(session.id)
                .unwrap()
                .status
                .is_closed()
        );
        let before = std::fs::metadata(repo.join("background-writes"))
            .unwrap()
            .len();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let writer_progressed = loop {
            if std::time::Instant::now() >= deadline {
                break false;
            }
            if std::fs::metadata(repo.join("background-writes"))
                .unwrap()
                .len()
                > before
            {
                break std::time::Instant::now() < deadline;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(
            writer_progressed,
            "test must exercise a writer after supervisor exit"
        );
        std::fs::remove_file(&hold).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while crate::broker::session_pid_alive(group) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            !crate::broker::session_pid_alive(group),
            "group should become reclaimable only after all members exit"
        );
        // The checkout holds the writer's uncommitted output: the first look
        // leaves the closing-soon note, a look after it has stood closes.
        broker.agents(i64::MAX).unwrap();
        let views = broker.agents(i64::MAX).unwrap();
        let view = views
            .iter()
            .find(|view| view.session.id == session.id)
            .unwrap();
        assert_eq!(view.pid_alive, Some(false));
        assert!(view.derived_status.is_closed());
        assert_writer_stops(&repo);
    }
    #[test]
    fn invalid_session_ownership_stays_protected_without_group_zero_probe() {
        for pid in [0, -1, i64::from(i32::MAX) + 1] {
            assert!(crate::broker::session_pid_alive(pid));
        }
    }
}
