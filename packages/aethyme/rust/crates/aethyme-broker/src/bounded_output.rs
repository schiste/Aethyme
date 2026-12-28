//! Run a child process to completion within a wall-clock budget.
//!
//! `Command::output` has no deadline, so a wedged child (a git waiting on an
//! unreachable remote, a lock held by a dead process) hangs its caller for as
//! long as the child lives (#219). This is the generic bounded variant. The
//! admission lane in `operations.rs` has its own `output_within`, which is
//! bound to that lane's error type and heartbeat; it can move onto this helper
//! in a follow-up.

use std::fs::File;
use std::io::{self, Read, Write};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod bounds;
mod capture;
mod capture_stdin;
mod deadline_child;
mod deadline_group;
mod group_spawn;
mod limited;
mod owned_group;
mod pipeline;
mod probe_child;
mod probe_cleanup;
#[cfg(not(any(unix, windows)))]
mod probe_other;
mod probe_unix;
#[cfg(windows)]
mod probe_windows;
mod readers;
mod readiness;
mod stream;
mod terminal;
mod within;
mod write_probe;

use bounds::checked_deadline;
use bounds::checked_stream_limit;
#[cfg(unix)]
use capture::owned_group_capture;
use capture_stdin::capture_with_stdin;
pub(crate) use deadline_child::lead_own_process_group;
pub(crate) use deadline_child::poll_deadline_child;
pub(crate) use deadline_child::stop_deadline_child;
#[cfg(unix)]
use deadline_group::stop_owned_deadline_group;
#[cfg(unix)]
#[cfg(test)]
use deadline_group::stop_owned_deadline_group_with;
#[cfg(unix)]
#[cfg(test)]
use group_spawn::OWNED_GROUP_SPAWN;
#[cfg(unix)]
use group_spawn::spawn_in_owned_group;
pub(crate) use group_spawn::spawn_serialized;
pub(crate) use limited::LimitedOutput;
pub(crate) use limited::LimitedStreamOutput;
pub(crate) use limited::output_limited;
pub(crate) use limited::output_with_input_limited;
pub(crate) use owned_group::OwnedGroupEnd;
pub(crate) use owned_group::PartialOutput;
#[cfg(unix)]
pub(crate) use owned_group::output_limited_in_owned_group;
#[cfg(unix)]
pub(crate) use owned_group::output_limited_in_owned_group_until;
#[cfg(unix)]
pub(crate) use owned_group::output_limited_in_owned_group_until_matched;
pub(crate) use pipeline::LimitedPipelineOutput;
pub(crate) use pipeline::pipeline_with_input_limited;
#[cfg(test)]
use pipeline::spawn_pipeline_second;
#[cfg(unix)]
use probe_child::OwnedProbeChild;
#[cfg(unix)]
use probe_cleanup::OWNED_GROUP_SETTLE;
#[cfg(unix)]
use probe_cleanup::group_absent_within;
#[cfg(unix)]
use probe_cleanup::leader_exited_unreaped;
#[cfg(unix)]
use probe_cleanup::validate_owned_probe_cleanup;
#[cfg(not(any(unix, windows)))]
use probe_other::ProbeStreamRead;
#[cfg(not(any(unix, windows)))]
use probe_other::read_probe_stream;
#[cfg(not(any(unix, windows)))]
use probe_other::set_probe_nonblocking;
#[cfg(any(unix, windows))]
use probe_unix::ProbeStreamRead;
#[cfg(unix)]
use probe_unix::read_probe_stream;
#[cfg(unix)]
use probe_unix::set_probe_nonblocking;
#[cfg(windows)]
use probe_windows::read_probe_stream;
#[cfg(windows)]
use probe_windows::set_probe_nonblocking;
use readers::join_reader;
use readers::spawn_reader;
pub(crate) use readers::tail_lines;
pub(crate) use readiness::ExitWait;
use readiness::OutputPipe;
#[cfg(unix)]
pub(crate) use stream::stream_stdout_to_writer_limited_in_owned_group;
#[cfg(not(unix))]
pub(crate) use stream::stream_stdout_to_writer_limited_in_owned_group;
#[cfg(unix)]
use terminal::DEADLINE_GROUP_TERM_GRACE;
#[cfg(unix)]
use terminal::foreground_of_controlling_terminal;
#[cfg(all(unix, test))]
pub(crate) use terminal::process_gone_within;
#[cfg(all(unix, test))]
pub(crate) use terminal::without_terminal_check;
use within::LimitedChild;
pub(crate) use within::output_within;
pub(crate) use within::output_within_own_group;
#[cfg(unix)]
use write_probe::WriteProbeStreamRead;
#[cfg(not(unix))]
pub(crate) use write_probe::output_limited_in_owned_group;
#[cfg(not(unix))]
pub(crate) use write_probe::output_limited_in_owned_group_until;
#[cfg(not(unix))]
pub(crate) use write_probe::output_limited_in_owned_group_until_matched;
#[cfg(unix)]
use write_probe::write_probe_stream;

/// How long to wait between exit checks while the child still holds its
/// output pipes open. Pipe closure wakes the wait early, so this only bounds
/// how late a child that exits without closing them is noticed.
const POLL: Duration = Duration::from_millis(50);

/// The same for the loops that read the pipes themselves: data and
/// end-of-file wake them at once.
const OUTPUT_WAIT: Duration = Duration::from_millis(10);

#[cfg(test)]
#[test]
fn log_tail_preserves_leading_spaces_and_handles_empty_limits() {
    assert!(tail_lines("text", 0).is_empty());
    assert_eq!(tail_lines("a\n \n b\t\r\nc\n\n", 2), [" b", "c"]);
    assert_eq!(tail_lines("one\n", usize::MAX), ["one"]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    /// A group whose leader finished is settled without any grace period:
    /// with no member left nothing waits and no cleanup is counted; a member
    /// left behind is killed while the leader still reserves the group id,
    /// and the call returns only once the group is proved gone. The member
    /// blocks until released, so neither case depends on runner speed.
    #[cfg(unix)]
    #[test]
    fn a_finished_group_is_killed_before_its_leader_is_reaped() {
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let mut alone = Command::new("/bin/sh");
        alone.args(["-c", "printf done"]);
        let output = output_limited_in_owned_group(&mut alone, Duration::from_secs(600), 64)
            .expect("a finished leader is reaped");
        assert!(matches!(output, LimitedOutput::Completed(ref out) if out.stdout == b"done"));
        assert!(
            !recorder
                .totals()
                .1
                .contains_key("owned_group_members_after_exit"),
            "nothing was left to wait for"
        );

        let dir = tempfile::tempdir().unwrap();
        let release = dir.path().join("release");
        let pid_file = dir.path().join("member.pid");
        let mut leaves_member = Command::new("/bin/sh");
        leaves_member.args([
            "-c",
            &format!(
                "(while [ ! -e '{release}' ]; do sleep 0.05; done) >/dev/null 2>&1 </dev/null &\necho $! > '{pid}.tmp' && mv '{pid}.tmp' '{pid}'\nexit 7",
                release = release.display(),
                pid = pid_file.display(),
            ),
        ]);
        let result =
            output_limited_in_owned_group(&mut leaves_member, Duration::from_secs(600), 64);
        let member: i32 = std::fs::read_to_string(&pid_file)
            .expect("the leader recorded its member before exiting")
            .trim()
            .parse()
            .unwrap();
        // SAFETY: signal zero only checks that the process exists.
        let member_gone = unsafe { libc::kill(member, 0) } != 0;
        std::fs::write(&release, "").unwrap();
        let Ok(LimitedOutput::Completed(output)) = result else {
            panic!("the member was killed and the group proved gone: {result:?}");
        };
        assert_eq!(output.status.code(), Some(7), "the leader's own status");
        assert!(member_gone, "the member left behind was killed");
    }

    /// Overlapping spawns leak pipe ends into each other's children, so an
    /// owned-group spawn waits for the one in progress.
    #[cfg(unix)]
    #[test]
    fn owned_group_spawns_never_overlap() {
        let held = OWNED_GROUP_SPAWN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (sender, receiver) = mpsc::channel();
        let spawner = std::thread::spawn(move || {
            let mut command = Command::new("true");
            let result = output_limited_in_owned_group(&mut command, Duration::from_secs(60), 64);
            sender.send(()).unwrap();
            result
        });
        assert!(
            receiver.recv_timeout(Duration::from_millis(300)).is_err(),
            "a spawn ran while another held the claim"
        );
        drop(held);
        assert!(matches!(
            spawner.join().unwrap().unwrap(),
            LimitedOutput::Completed(_)
        ));
    }

    #[cfg(unix)]
    fn assert_process_absent(pid: u32) {
        // SAFETY: signal zero only checks whether the child PID still exists.
        let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
        assert_eq!(result, -1, "child process {pid} must have been reaped");
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH),
            "child process {pid} must be absent, not merely inaccessible"
        );
    }

    fn file_input(bytes: &[u8]) -> File {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        file
    }

    #[test]
    fn limited_output_retains_status_and_both_streams() {
        let LimitedOutput::Completed(output) = output_limited(
            Command::new("sh").args(["-c", "printf out; printf err >&2; exit 7"]),
            Duration::from_secs(5),
            3,
        )
        .unwrap() else {
            panic!("finite child must complete");
        };
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(output.stdout, b"out");
        assert_eq!(output.stderr, b"err");
    }

    #[test]
    fn limited_output_refuses_either_stream_overflow() {
        for script in ["printf four", "printf four >&2"] {
            assert!(matches!(
                output_limited(
                    Command::new("sh").args(["-c", script]),
                    Duration::from_secs(5),
                    3,
                )
                .unwrap(),
                LimitedOutput::OutputLimit
            ));
        }
    }

    #[test]
    fn limited_output_refuses_zero_budget_without_launching() {
        assert!(matches!(
            output_limited(
                &mut Command::new("aethyme-must-not-exist"),
                Duration::ZERO,
                32,
            )
            .unwrap(),
            LimitedOutput::Deadline
        ));
    }

    #[test]
    fn limited_output_kills_only_its_own_expired_child() {
        let started = Instant::now();
        assert!(matches!(
            output_limited(
                Command::new("sh").args(["-c", "exec sleep 30"]),
                Duration::from_millis(100),
                32,
            )
            .unwrap(),
            LimitedOutput::Deadline
        ));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn expired_output_closes_pipes_still_inherited_by_a_descendant() {
        let directory = tempfile::tempdir().unwrap();
        let result_path = directory.path().join("pipe-result");
        let mut command = Command::new("sh");
        // The probe write runs in its own subshell: macOS /bin/sh (bash 3.2)
        // keeps a failed builtin `printf`'s bytes buffered and flushes them
        // into the next redirect, which would turn "closed" into "xclosed".
        command.args([
            "-c",
            "(trap '' PIPE; sleep 0.2; if (printf x) 2>/dev/null; then printf open > \"$PIPE_RESULT\"; else printf closed > \"$PIPE_RESULT\"; fi) & wait",
        ]);
        command.env("PIPE_RESULT", &result_path);
        assert!(matches!(
            output_limited(&mut command, Duration::from_millis(80), 32).unwrap(),
            LimitedOutput::Deadline
        ));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::read(&result_path) {
                Ok(bytes) if !bytes.is_empty() => {
                    assert_eq!(bytes, b"closed", "cancelled capture must close its readers");
                    break;
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => panic!("read descendant result: {error}"),
            }
            assert!(
                Instant::now() < deadline,
                "descendant did not report pipe state"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn bounded_file_input_returns_output_and_status() {
        let expected = vec![b'x'; 128 * 1024];
        let LimitedOutput::Completed(output) = output_with_input_limited(
            &mut Command::new("cat"),
            file_input(&expected),
            Duration::from_secs(5),
            expected.len(),
        )
        .unwrap() else {
            panic!("finite file-backed input must complete");
        };
        assert!(output.status.success());
        assert_eq!(output.stdout, expected);
        assert!(output.stderr.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn bounded_file_input_refuses_zero_budget_without_spawning() {
        assert!(matches!(
            output_with_input_limited(
                &mut Command::new("bounded-input-must-not-spawn"),
                file_input(b""),
                Duration::ZERO,
                64,
            )
            .unwrap(),
            LimitedOutput::Deadline
        ));
    }

    #[cfg(unix)]
    #[test]
    fn bounded_file_input_kills_its_direct_child_at_deadline() {
        let started = Instant::now();
        assert!(matches!(
            output_with_input_limited(
                Command::new("sh").args(["-c", "exec sleep 30"]),
                file_input(b"HEAD:src/slow-read.rs\n"),
                Duration::from_millis(80),
                64,
            )
            .unwrap(),
            LimitedOutput::Deadline
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn bounded_file_input_returns_on_deadline_when_a_descendant_holds_a_pipe() {
        let started = Instant::now();
        assert!(matches!(
            output_with_input_limited(
                Command::new("sh").args(["-c", "(sleep 1.5) & exit 0"]),
                file_input(b""),
                Duration::from_millis(80),
                64,
            )
            .unwrap(),
            LimitedOutput::Deadline
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(1600));
    }

    #[cfg(unix)]
    #[test]
    fn bounded_pipeline_streams_file_input_through_large_intermediate_output() {
        let expected = vec![b'x'; 128 * 1024];
        let mut first = Command::new("cat");
        let mut second = Command::new("cat");
        let LimitedPipelineOutput::Completed {
            first_status,
            first_stderr,
            second,
        } = pipeline_with_input_limited(
            &mut first,
            file_input(&expected),
            &mut second,
            Duration::from_secs(5),
            expected.len(),
        )
        .unwrap()
        else {
            panic!("finite pipeline must complete");
        };
        assert!(first_status.success());
        assert!(second.status.success());
        assert!(first_stderr.is_empty());
        assert!(second.stderr.is_empty());
        assert_eq!(second.stdout, expected);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_pipeline_output_limit_reaps_both_owned_children() {
        let dir = tempfile::tempdir().unwrap();
        let first_pid_path = dir.path().join("first-pid");
        let second_pid_path = dir.path().join("second-pid");
        let mut first = Command::new("sh");
        first.args([
            "-c",
            "echo $$ > \"$1\"; printf 'go\\n'; exec sleep 30",
            "sh",
        ]);
        first.arg(&first_pid_path);
        let mut second = Command::new("sh");
        second.args([
            "-c",
            "IFS= read -r _; echo $$ > \"$1\"; printf overflow; exec sleep 30",
            "sh",
        ]);
        second.arg(&second_pid_path);
        assert!(matches!(
            pipeline_with_input_limited(
                &mut first,
                file_input(b""),
                &mut second,
                Duration::from_secs(5),
                3,
            )
            .unwrap(),
            LimitedPipelineOutput::OutputLimit
        ));
        let first_pid = std::fs::read_to_string(first_pid_path)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let second_pid = std::fs::read_to_string(second_pid_path)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_process_absent(first_pid);
        assert_process_absent(second_pid);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_pipeline_deadline_does_not_wait_for_an_inherited_pipe() {
        let started = Instant::now();
        let mut first = Command::new("sh");
        first.args(["-c", "(sleep 1.5) & exit 0"]);
        let mut second = Command::new("cat");
        assert!(matches!(
            pipeline_with_input_limited(
                &mut first,
                file_input(b""),
                &mut second,
                Duration::from_millis(80),
                64,
            )
            .unwrap(),
            LimitedPipelineOutput::Deadline
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(1600));
    }

    #[cfg(unix)]
    #[test]
    fn bounded_pipeline_reaps_first_child_when_second_spawn_fails() {
        let first = Command::new("sh")
            .args(["-c", "exec sleep 30"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let first_pid = first.id();
        let mut first = LimitedChild(first);
        let first_stdout = first.0.stdout.take().unwrap();
        let missing = tempfile::tempdir()
            .unwrap()
            .path()
            .join("missing-second-command");
        let mut second = Command::new(missing);
        assert!(spawn_pipeline_second(first, first_stdout, &mut second).is_err());
        assert_process_absent(first_pid);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_pipeline_reports_first_spawn_failure_without_starting_second() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("second-started");
        let mut first = Command::new(dir.path().join("missing-first-command"));
        let mut second = Command::new("sh");
        second.args(["-c", "touch \"$1\"", "sh"]);
        second.arg(&marker);
        let error = pipeline_with_input_limited(
            &mut first,
            file_input(b""),
            &mut second,
            Duration::from_secs(5),
            64,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!marker.exists(), "the second child must not start");
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipeline_streams_output_and_observes_eof() {
        let mut first = Command::new("cmd");
        first.args(["/D", "/C", "echo bounded-pipeline"]);
        let mut second = Command::new("cmd");
        second.args(["/D", "/C", "more"]);
        let LimitedPipelineOutput::Completed {
            first_status,
            first_stderr,
            second,
        } = pipeline_with_input_limited(
            &mut first,
            file_input(b""),
            &mut second,
            Duration::from_secs(5),
            128,
        )
        .unwrap()
        else {
            panic!("finite Windows pipeline must close its captured pipes");
        };
        assert!(first_status.success());
        assert!(second.status.success());
        assert!(first_stderr.is_empty());
        assert!(second.stderr.is_empty());
        assert!(String::from_utf8_lossy(&second.stdout).contains("bounded-pipeline"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipeline_deadline_bounds_a_blocked_reader() {
        let started = Instant::now();
        let mut first = Command::new("cmd");
        first.args(["/D", "/C", "for /L %i in (1,1,2147483647) do @rem"]);
        let mut second = Command::new("cmd");
        second.args(["/D", "/C", "more"]);
        assert!(matches!(
            pipeline_with_input_limited(
                &mut first,
                file_input(b""),
                &mut second,
                Duration::from_millis(100),
                128,
            )
            .unwrap(),
            LimitedPipelineOutput::Deadline
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipeline_enforces_captured_output_limit() {
        let mut first = Command::new("cmd");
        first.args(["/D", "/C", "echo overflow"]);
        let mut second = Command::new("cmd");
        second.args(["/D", "/C", "more"]);
        assert!(matches!(
            pipeline_with_input_limited(
                &mut first,
                file_input(b""),
                &mut second,
                Duration::from_secs(5),
                3,
            )
            .unwrap(),
            LimitedPipelineOutput::OutputLimit
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipe_polling_collects_output_and_observes_eof() {
        let LimitedOutput::Completed(output) = output_with_input_limited(
            Command::new("cmd").args(["/C", "echo bounded-pipe"]),
            file_input(b""),
            Duration::from_secs(5),
            128,
        )
        .unwrap() else {
            panic!("finite Windows child must close its captured pipes");
        };
        assert!(output.status.success());
        assert!(output.stdout.starts_with(b"bounded-pipe"));
        assert!(output.stderr.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn owned_probe_cleanup_discharges_kill_eperm_only_after_final_absence() {
        // TERM succeeded; KILL can report EPERM when the only remaining group
        // member is the unreaped zombie leader. That error is safe to discharge
        // only after reaping and a successful final absence probe.
        assert!(
            validate_owned_probe_cleanup(
                true,
                Ok(true),
                None,
                Some(io::Error::from_raw_os_error(libc::EPERM)),
            )
            .is_ok()
        );

        assert!(
            validate_owned_probe_cleanup(
                true,
                Ok(false),
                None,
                Some(io::Error::from_raw_os_error(libc::EPERM)),
            )
            .is_err(),
            "a surviving member must remain an error"
        );
        assert!(
            validate_owned_probe_cleanup(
                true,
                Err(io::Error::from_raw_os_error(libc::EPERM)),
                None,
                Some(io::Error::from_raw_os_error(libc::EPERM)),
            )
            .is_err(),
            "an unknown final probe must remain an error"
        );
        assert!(
            validate_owned_probe_cleanup(
                false,
                Ok(true),
                None,
                Some(io::Error::from_raw_os_error(libc::EPERM)),
            )
            .is_err(),
            "absence cannot discharge an error before the leader is reaped"
        );
    }

    #[cfg(unix)]
    #[test]
    fn owned_probe_group_accepts_signal_error_after_successful_leader_exit() {
        let started = Instant::now();
        let output = output_limited_in_owned_group(
            Command::new("sh").args(["-c", "exit 0"]),
            Duration::from_secs(2),
            64,
        )
        .expect("a final process-group absence proof should discharge a zombie-only signal error");
        assert!(started.elapsed() < Duration::from_secs(2));
        match output {
            LimitedOutput::Completed(output) => {
                assert_eq!(output.status.code(), Some(0));
                assert!(output.stdout.is_empty());
                assert!(output.stderr.is_empty());
            }
            _ => panic!("an immediately exiting leader should return its output"),
        }
    }

    #[cfg(unix)]
    fn assert_owned_probe_stops_cooperative_descendant(
        script: &str,
        budget: Duration,
        max_stream_bytes: usize,
        expected: fn(LimitedOutput),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("descendant-survived");
        let started = Instant::now();
        let output = output_limited_in_owned_group(
            Command::new("sh")
                .args(["-c", script])
                .env("PROFILE_PROBE_MARKER", &marker),
            budget,
            max_stream_bytes,
        )
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "owned-group cleanup must stay within its finite bound"
        );
        expected(output);
        std::thread::sleep(Duration::from_millis(600));
        assert!(
            !marker.exists(),
            "cooperative descendant must be stopped before the owned probe returns"
        );
    }

    #[cfg(unix)]
    #[test]
    fn owned_probe_group_deadline_stops_cooperative_descendant() {
        assert_owned_probe_stops_cooperative_descendant(
            "(sleep 0.45; printf escaped > \"$PROFILE_PROBE_MARKER\") & wait",
            Duration::from_millis(80),
            64,
            |output| assert!(matches!(output, LimitedOutput::Deadline)),
        );
    }

    #[cfg(unix)]
    #[test]
    fn owned_probe_group_output_limit_stops_cooperative_descendant() {
        assert_owned_probe_stops_cooperative_descendant(
            "(sleep 0.45; printf escaped > \"$PROFILE_PROBE_MARKER\") & printf overflow; wait",
            Duration::from_secs(2),
            3,
            |output| assert!(matches!(output, LimitedOutput::OutputLimit)),
        );
    }

    #[cfg(unix)]
    #[test]
    fn owned_probe_group_cleans_closed_pipe_descendant_after_leader_exit() {
        assert_owned_probe_stops_cooperative_descendant(
            "(sleep 0.45; printf escaped > \"$PROFILE_PROBE_MARKER\") >/dev/null 2>&1 & exit 0",
            Duration::from_secs(2),
            64,
            |output| match output {
                LimitedOutput::Completed(output) => {
                    assert_eq!(output.status.code(), Some(0));
                    assert!(output.stdout.is_empty());
                    assert!(output.stderr.is_empty());
                }
                _ => panic!("a finite leader exit should return its output"),
            },
        );
    }

    #[cfg(unix)]
    #[test]
    fn owned_probe_group_cleans_pipe_holding_descendant_after_leader_exit() {
        assert_owned_probe_stops_cooperative_descendant(
            "(sleep 0.45; printf escaped > \"$PROFILE_PROBE_MARKER\") & printf leader; exit 0",
            Duration::from_secs(2),
            64,
            |output| match output {
                LimitedOutput::Completed(output) => {
                    assert_eq!(output.status.code(), Some(0));
                    assert_eq!(output.stdout, b"leader");
                    assert!(output.stderr.is_empty());
                }
                _ => panic!("a finite leader exit should return its output"),
            },
        );
    }

    #[cfg(unix)]
    #[test]
    fn owned_group_stream_writes_exact_stdout_cap_and_collects_bounded_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("streamed");
        let mut output_file = File::create(&output_path).unwrap();
        let output = stream_stdout_to_writer_limited_in_owned_group(
            Command::new("sh").args(["-c", "printf 12345678; printf note >&2"]),
            Duration::from_secs(2),
            8,
            16,
            &mut output_file,
        )
        .unwrap();

        match output {
            LimitedStreamOutput::Completed {
                status,
                stdout_bytes,
                stderr,
            } => {
                assert!(status.success());
                assert_eq!(stdout_bytes, 8);
                assert_eq!(stderr, b"note");
            }
            other => panic!("exact-cap stream should complete, got {other:?}"),
        }
        drop(output_file);
        assert_eq!(std::fs::read(output_path).unwrap(), b"12345678");
    }

    #[cfg(unix)]
    #[test]
    fn owned_group_stream_does_not_write_the_stdout_overflow_probe() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("streamed");
        let marker = dir.path().join("descendant-survived");
        let mut output_file = File::create(&output_path).unwrap();
        let output = stream_stdout_to_writer_limited_in_owned_group(
            Command::new("sh")
                .args([
                    "-c",
                    "(sleep 0.45; printf escaped > \"$PROFILE_PROBE_MARKER\") & printf 123456789; wait",
                ])
                .env("PROFILE_PROBE_MARKER", &marker),
            Duration::from_secs(2),
            8,
            16,
            &mut output_file,
        )
        .unwrap();
        assert!(matches!(output, LimitedStreamOutput::StdoutLimit));
        drop(output_file);
        assert_eq!(std::fs::read(output_path).unwrap(), b"12345678");
        std::thread::sleep(Duration::from_millis(600));
        assert!(
            !marker.exists(),
            "overflow must stop the owned process group"
        );
    }

    /// Hands the stream on to `output`, then tells the child it was written.
    #[cfg(unix)]
    struct ReleasingWriter {
        output: File,
        release: File,
    }

    #[cfg(unix)]
    impl Write for ReleasingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let written = self.output.write(bytes)?;
            self.release.write_all(b"\n")?;
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.output.flush()
        }
    }

    /// The two streams are read in turn, so a child that writes both at once
    /// can pass the stderr limit before its stdout was read, and what it had
    /// printed is then dropped with the group. The child here waits, on a
    /// named pipe, until its stdout is in the file.
    #[cfg(unix)]
    #[test]
    fn owned_group_stream_bounds_stderr_and_cleans_up_on_deadline() {
        use std::os::unix::ffi::OsStrExt as _;

        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("streamed");
        let release_path = dir.path().join("release");
        let encoded = std::ffi::CString::new(release_path.as_os_str().as_bytes()).unwrap();
        // SAFETY: the path is a valid terminated string, retained through mkfifo.
        assert_eq!(unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) }, 0);
        let mut writer = ReleasingWriter {
            output: File::create(&output_path).unwrap(),
            // Open for both, so that neither end waits for the other to open.
            release: File::options()
                .read(true)
                .write(true)
                .open(&release_path)
                .unwrap(),
        };
        let output = stream_stdout_to_writer_limited_in_owned_group(
            Command::new("sh")
                .args([
                    "-c",
                    "printf data; read -r written < \"$RELEASE\"; printf 12345 >&2",
                ])
                .env("RELEASE", &release_path),
            Duration::from_secs(30),
            16,
            4,
            &mut writer,
        )
        .unwrap();
        assert!(matches!(output, LimitedStreamOutput::StderrLimit));
        drop(writer);
        assert_eq!(std::fs::read(&output_path).unwrap(), b"data");

        let mut output_file = File::create(&output_path).unwrap();
        let started = Instant::now();
        let output = stream_stdout_to_writer_limited_in_owned_group(
            Command::new("sh").args(["-c", "printf before; sleep 2"]),
            Duration::from_millis(100),
            64,
            16,
            &mut output_file,
        )
        .unwrap();
        assert!(matches!(output, LimitedStreamOutput::Deadline));
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(output_file);
        assert_eq!(std::fs::read(output_path).unwrap(), b"before");
    }

    #[test]
    fn a_child_that_finishes_in_time_returns_its_output_and_status() {
        let output = output_within(
            Command::new("sh").args(["-c", "printf out; printf err >&2; exit 3"]),
            Duration::from_secs(30),
        )
        .unwrap()
        .expect("finished within the budget");
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"out");
        assert_eq!(output.stderr, b"err");
    }

    #[test]
    fn a_child_that_outlives_the_budget_is_killed_and_reported() {
        let started = Instant::now();
        let output = output_within(
            Command::new("sh").args(["-c", "exec sleep 30"]),
            Duration::from_millis(200),
        )
        .unwrap();
        assert!(output.is_none(), "a sleeping child must time out");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the wait must end near the budget, not when the child does"
        );
    }

    /// A transfer that outlives its deadline is stopped with everything it
    /// started. A grandchild left running is gone afterwards, both when the
    /// child waits for it and when the child already exited while the
    /// grandchild still holds its output. Killing only the child, as before,
    /// left the grandchild running (as a push's `pack-objects` or remote
    /// helper kept sending). The grandchild is bounded and released, so a
    /// failure leaves nothing behind for long.
    #[cfg(unix)]
    #[test]
    fn a_deadline_stops_every_process_a_grouped_child_started() {
        for (leader_tail, counter) in [
            ("wait", "deadline_group_kill_exited_on_term"),
            ("exit 0", "deadline_group_kill_already_gone"),
        ] {
            let recorder = crate::phase_telemetry::Recorder::default();
            let _installed = crate::phase_telemetry::install(recorder.clone());
            let dir = tempfile::tempdir().unwrap();
            let release = dir.path().join("release");
            let pid_file = dir.path().join("grandchild.pid");
            let mut command = Command::new("/bin/sh");
            command.args([
                "-c",
                &format!(
                    "(i=0; while [ ! -e '{release}' ] && [ \"$i\" -lt 600 ]; do sleep 0.05; i=$((i + 1)); done) &\necho $! > '{pid}.tmp' && mv '{pid}.tmp' '{pid}'\n{leader_tail}",
                    release = release.display(),
                    pid = pid_file.display(),
                ),
            ]);
            let output = without_terminal_check(|| {
                output_within_own_group(&mut command, Duration::from_secs(2))
            })
            .unwrap();
            let grandchild: i32 = std::fs::read_to_string(&pid_file)
                .expect("the child recorded its grandchild")
                .trim()
                .parse()
                .unwrap();
            let gone = process_gone_within(grandchild, Duration::from_secs(5));
            std::fs::write(&release, "").unwrap();
            assert!(output.is_none(), "{leader_tail}: the child must time out");
            assert!(gone, "{leader_tail}: the grandchild outlived the deadline");
            let counters = recorder.totals().1;
            assert!(
                counters.contains_key(counter),
                "{leader_tail}: expected {counter}, got {:?}",
                counters.keys().collect::<Vec<_>>()
            );
        }
    }

    /// An exit probe that fails with anything but `ECHILD` has not reaped
    /// the leader, so it still anchors its group: the group is still stopped,
    /// grandchild included, instead of waiting for the leader to exit on its
    /// own. `ECHILD` (reaped elsewhere) sends no signal at all.
    #[cfg(unix)]
    #[test]
    fn a_failed_exit_probe_still_stops_the_group_unless_the_leader_was_reaped() {
        use std::os::unix::process::CommandExt as _;
        use std::os::unix::process::ExitStatusExt as _;

        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let mut child = Command::new("/bin/sh")
            .args([
                "-c",
                &format!(
                    "sleep 30 &\necho $! > '{pid}.tmp' && mv '{pid}.tmp' '{pid}'\nwait",
                    pid = pid_file.display(),
                ),
            ])
            .process_group(0)
            .spawn()
            .unwrap();
        let ready = Instant::now() + Duration::from_secs(10);
        while !pid_file.exists() && Instant::now() < ready {
            std::thread::sleep(Duration::from_millis(10));
        }
        let grandchild: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let group = child.id() as i32;
        let started = Instant::now();
        let status = stop_owned_deadline_group_with(&mut child, group, |_| {
            Err(io::Error::from_raw_os_error(libc::EINVAL))
        })
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the stop waited for the leader to exit on its own"
        );
        assert!(
            status.signal().is_some(),
            "the leader was signalled: {status:?}"
        );
        assert!(
            process_gone_within(grandchild, Duration::from_secs(5)),
            "the grandchild survived a failed exit probe"
        );
        let counters = recorder.totals().1;
        assert!(counters.contains_key("deadline_group_exit_probe_failed"));
        assert!(!counters.contains_key("deadline_group_kill_unanchored"));

        let mut short = Command::new("sleep")
            .arg("0.3")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = short.id() as i32;
        let status = stop_owned_deadline_group_with(&mut short, group, |_| {
            Err(io::Error::from_raw_os_error(libc::ECHILD))
        })
        .unwrap();
        assert_eq!(
            status.code(),
            Some(0),
            "an unanchored leader is never signalled"
        );
        assert!(
            recorder
                .totals()
                .1
                .contains_key("deadline_group_kill_unanchored")
        );
    }

    #[test]
    fn output_larger_than_a_pipe_buffer_does_not_deadlock() {
        let output = output_within(
            Command::new("sh").args(["-c", "head -c 1000000 /dev/zero"]),
            Duration::from_secs(30),
        )
        .unwrap()
        .expect("finished within the budget");
        assert_eq!(output.stdout.len(), 1_000_000);
    }

    /// #1524: a group whose members take longer than the probe's own 200 ms
    /// to finish exiting is still proven absent once they do.
    #[cfg(unix)]
    #[test]
    fn owned_group_absence_waits_for_members_still_exiting() {
        use std::os::unix::process::CommandExt as _;
        let mut child = Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = child.id() as i32;
        assert!(!crate::gates::gate_process_group_absent(group));
        let killer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            child.kill().unwrap();
            child.wait().unwrap();
        });
        assert!(
            group_absent_within(group, OWNED_GROUP_SETTLE),
            "absence is proven once the member has exited"
        );
        killer.join().unwrap();
    }
}
