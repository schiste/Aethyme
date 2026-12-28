//! Private process-group supervision for noninteractive broker commands.
//!
//! This is a lifecycle guard, not a sandbox: a command that deliberately leaves
//! its process group is outside the guarantee. The caller preserves the
//! repository command's argv and inherited stdio, except that JSON-mode guarded
//! exec routes child stdout to stderr. Preparation starts the helper
//! with null stdin; generic guarded execution preserves inherited stdin. A normal
//! in-group descendant is stopped when the helper exits.

use std::io;
#[cfg(unix)]
use std::os::fd::{AsRawFd as _, FromRawFd as _, RawFd};
use std::path::{Path, PathBuf};

mod construct;
mod dispatch;
mod errors;
mod frame_payload;
mod frames;
mod helper;
mod helper_control;
mod mode;
mod ping;
mod poll;
mod process_group;
mod read_frames;
mod run;
mod run_dispatch;
mod setup;
mod socket_io;
mod spawn;
mod start;
mod terminate;
#[cfg(not(unix))]
mod unsupported;
mod unsupported_run;
mod write_frames;

pub(crate) use dispatch::dispatch;
#[cfg(not(unix))]
pub(crate) use dispatch::dispatch;
pub(crate) use errors::CommandDispatchState;
pub(crate) use errors::CommandResult;
pub(crate) use errors::CommandTermination;
pub(crate) use errors::GenericExecMode;
use errors::WireCommandStartError;
#[cfg(unix)]
use frame_payload::frame_length;
#[cfg(unix)]
use frame_payload::serialize_frame_payload;
use frames::HelperFrame;
use frames::ParentFrame;
use frames::ParentFrameRef;
use frames::WireIoErrorKind;
#[cfg(unix)]
use helper::run_helper;
#[cfg(unix)]
use helper_control::observe_direct_child;
#[cfg(unix)]
use helper_control::stop_owned_command;
#[cfg(unix)]
use helper_control::terminate_owned_group_from_live_helper;
#[cfg(unix)]
use helper_control::validate_control_socket;
#[cfg(unix)]
pub(crate) use mode::generic_exec_mode;
#[cfg(not(unix))]
pub(crate) use mode::generic_exec_mode;
#[cfg(test)]
use mode::select_generic_exec_mode;
pub(crate) use mode::select_guarded_exec_timeout;
#[cfg(unix)]
use ping::Ping;
#[cfg(unix)]
use ping::ping_helper;
#[cfg(unix)]
use poll::ControlPoll;
#[cfg(unix)]
use poll::poll_control;
#[cfg(unix)]
use poll::poll_writable;
#[cfg(unix)]
use process_group::close_unrelated_descriptors;
#[cfg(unix)]
use process_group::wait_process_group_absent;
#[cfg(unix)]
#[cfg(test)]
use process_group::wait_process_group_absent_with_probe;
#[cfg(unix)]
use read_frames::read_frame_timeout;
#[cfg(unix)]
use read_frames::read_frame_until;
#[cfg(unix)]
use setup::move_control_fd_above_stdio;
#[cfg(unix)]
use setup::validate_environment;
#[cfg(unix)]
use socket_io::read_exact_until;
#[cfg(unix)]
use socket_io::with_nonblocking;
#[cfg(unix)]
use socket_io::write_all_until;
#[cfg(unix)]
use write_frames::write_frame;
#[cfg(unix)]
use write_frames::write_frame_until;

const FLAG: &str = "--aethyme-inline-exec-supervisor-v4";

const FRAME_MAGIC: &[u8; 4] = b"AIX4";

const MAX_FRAME_BYTES: usize = 1024 * 1024;

const READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

// Polling for an idle control channel is short, but once a frame starts the
// complete frame still has a fixed assembly budget.
const FRAME_IO_TIMEOUT: std::time::Duration = READY_TIMEOUT;

const HELPER_EXIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

const GROUP_EXIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) const DEFAULT_GUARDED_EXEC_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(30 * 60);

#[derive(Debug)]
pub(crate) enum InlineExecError {
    Setup(io::Error),
    CommandStart(io::Error),
    CommandOutcomeUnknown(String),
    CleanupUnknown(String),
    OperationAfterDispatch(crate::BrokerOpError),
}

/// An exact helper that is ready to run one command. Preparation starts one
/// before opening its shared resource grant or writing cache/state paths; both
/// preparation and generic guarded execution create an instance immediately
/// before each command.
#[cfg(unix)]
pub(crate) struct InlineExecSupervisor {
    child: Option<std::process::Child>,
    control: Option<std::os::unix::net::UnixStream>,
    process_group: i32,
    terminalized: bool,
    observation: Option<crate::store::guarded_exec::HelperObservationTarget>,
    artifact_use: Option<crate::file_lock::artifact_use::ArtifactUseProducer>,
}

#[cfg(not(unix))]
pub(crate) struct InlineExecSupervisor;

#[cfg(unix)]
impl Drop for InlineExecSupervisor {
    fn drop(&mut self) {
        if !self.terminalized
            && let Err(reason) = self.terminate_and_verify()
        {
            crate::warn_unrecorded(
                "clean up process supervisor during drop",
                Err::<(), _>(io::Error::other(reason)),
            );
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn generic_mode_supervises_only_supported_hosts_without_a_controlling_terminal() {
        assert_eq!(
            select_generic_exec_mode(true, Ok(false)),
            GenericExecMode::Supervised
        );
        assert_eq!(
            select_generic_exec_mode(false, Ok(false)),
            GenericExecMode::Legacy(
                "process-group supervision supports only macOS and Linux".into()
            )
        );
        assert_eq!(
            select_generic_exec_mode(true, Ok(true)),
            GenericExecMode::Legacy("a controlling terminal is available".into())
        );
        assert_eq!(
            select_generic_exec_mode(true, Err("permission denied".into())),
            GenericExecMode::Legacy(
                "could not determine whether a controlling terminal is available: permission denied".into()
            )
        );
    }

    #[test]
    fn guarded_exec_timeout_is_defaulted_only_for_supervised_mode() {
        use std::time::Duration;

        assert_eq!(
            select_guarded_exec_timeout(&GenericExecMode::Supervised, None).unwrap(),
            Some(Duration::from_secs(30 * 60))
        );
        assert_eq!(
            select_guarded_exec_timeout(
                &GenericExecMode::Supervised,
                Some(Duration::from_secs(17))
            )
            .unwrap(),
            Some(Duration::from_secs(17))
        );
        assert_eq!(
            select_guarded_exec_timeout(&GenericExecMode::Legacy("tty".into()), None).unwrap(),
            None
        );
        assert!(
            select_guarded_exec_timeout(
                &GenericExecMode::Legacy("tty".into()),
                Some(Duration::from_secs(17))
            )
            .unwrap_err()
            .contains("tty")
        );
    }

    #[test]
    fn inline_helper_child_fixture() {
        if std::env::var_os("AETHYME_TEST_INLINE_EXEC_SUPERVISOR").is_some() {
            std::process::exit(super::run_helper().unwrap_or(125).into());
        }
    }

    fn start_helper() -> InlineExecSupervisor {
        InlineExecSupervisor::start(&std::env::current_exe().unwrap()).unwrap()
    }

    fn start_helper_with_watcher_failure() -> InlineExecSupervisor {
        InlineExecSupervisor::start_with_watcher_fault(
            &std::env::current_exe().unwrap(),
            true,
            false,
        )
        .unwrap()
    }

    fn start_helper_with_post_launch_failure() -> InlineExecSupervisor {
        InlineExecSupervisor::start_with_watcher_fault(
            &std::env::current_exe().unwrap(),
            false,
            true,
        )
        .unwrap()
    }

    #[test]
    fn artifact_use_marker_settles_after_owned_helper_group_quiescence() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = primary.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        let producer = match crate::file_lock::artifact_use::begin_artifact_use(
            primary.path(),
            &checkout,
            41,
            "supervised-test:41:child-settlement",
        )
        .unwrap()
        {
            crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => *producer,
            crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => {
                panic!("Unix test filesystem should support directory sync")
            }
        };

        let result = start_helper()
            .with_artifact_use(Some(producer))
            .run(
                &checkout,
                &["/bin/sh".into(), "-c".into(), "touch produced".into()],
                &[],
                || Ok(()),
            )
            .unwrap();

        assert!(result.succeeded);
        assert!(checkout.join("produced").exists());
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(primary.path(), &checkout)
                .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[test]
    fn group_cleanup_retries_permission_denial_until_absence_is_observed() {
        let mut probes = 0;
        wait_process_group_absent_with_probe(std::time::Duration::from_secs(1), || {
            probes += 1;
            Err(io::Error::from_raw_os_error(if probes == 1 {
                libc::EPERM
            } else {
                libc::ESRCH
            }))
        })
        .unwrap();
        assert_eq!(probes, 2, "only ESRCH can establish group absence");
    }

    #[test]
    fn group_cleanup_permission_denial_at_deadline_remains_unknown() {
        let mut probes = 0;
        let error = wait_process_group_absent_with_probe(std::time::Duration::ZERO, || {
            probes += 1;
            Err(io::Error::from_raw_os_error(libc::EPERM))
        })
        .unwrap_err();
        assert_eq!(probes, 1);
        assert!(error.contains("cannot verify helper process-group cleanup before deadline"));
        assert!(error.contains(&io::Error::from_raw_os_error(libc::EPERM).to_string()));
    }

    #[test]
    fn group_cleanup_other_probe_errors_remain_immediately_unknown() {
        let mut probes = 0;
        let error = wait_process_group_absent_with_probe(std::time::Duration::from_secs(1), || {
            probes += 1;
            Err(io::Error::from_raw_os_error(libc::EIO))
        })
        .unwrap_err();
        assert_eq!(probes, 1);
        assert!(error.contains("cannot verify helper process-group cleanup:"));
        assert!(error.contains(&io::Error::from_raw_os_error(libc::EIO).to_string()));
    }

    #[test]
    fn helper_preserves_argv_environment_stdio_and_exit_status() {
        let owner = tempfile::tempdir().unwrap();
        let output = owner.path().join("argv.txt");
        let supervisor = start_helper();
        let result = supervisor
            .run(
                owner.path(),
                &[
                    "/bin/sh".into(),
                    "-c".into(),
                    "printf '%s:%s:%s:%s' \"$FIRST_ARG\" \"$SECOND_ARG\" \"$1\" \"$2\" > \"$OUTPUT_PATH\"; exit 7".into(),
                    "shell-name".into(),
                    "".into(),
                    "literal\nargument".into(),
                ],
                &[
                    ("FIRST_ARG".into(), "one two".into()),
                    ("SECOND_ARG".into(), "three".into()),
                    (
                        "OUTPUT_PATH".into(),
                        output.to_string_lossy().into_owned(),
                    ),
                ],
                || Ok(()),
            )
            .unwrap();

        assert_eq!(result.exit_code, Some(7));
        assert!(!result.succeeded);
        assert_eq!(result.termination, CommandTermination::Exited);
        assert_eq!(
            std::fs::read_to_string(output).unwrap(),
            "one two:three::literal\nargument"
        );
    }

    #[test]
    fn command_deadline_includes_time_spent_in_heartbeat() {
        use std::time::Duration;

        let owner = tempfile::tempdir().unwrap();
        let result = start_helper()
            .run_with_timeout(
                owner.path(),
                &["/bin/sh".into(), "-c".into(), "sleep 30".into()],
                &[],
                Some(Duration::from_millis(100)),
                || {
                    std::thread::sleep(Duration::from_millis(200));
                    Ok(())
                },
            )
            .unwrap();

        assert_eq!(result.termination, CommandTermination::TimedOut);
        assert_eq!(result.exit_code, None);
        assert!(!result.succeeded);
        assert!(
            !result.command_started,
            "deadline expiry before the parent reads Started must remain unconfirmed"
        );
    }

    #[test]
    fn inherited_pipe_stdin_reaches_the_supervised_command() {
        use std::io::Write as _;
        use std::os::fd::FromRawFd as _;
        use std::process::Stdio;

        let owner = tempfile::tempdir().unwrap();
        let output = owner.path().join("stdin.txt");
        let mut fds = [-1; 2];
        // SAFETY: `fds` points to two writable `c_int` slots for `pipe` to fill.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // SAFETY: successful `pipe` initialized `fds[0]` as an owned read fd;
        // `File` takes responsibility for closing it exactly once.
        let reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
        // SAFETY: successful `pipe` initialized `fds[1]` as an owned write fd;
        // `File` takes responsibility for closing it exactly once.
        let mut writer = unsafe { std::fs::File::from_raw_fd(fds[1]) };
        writer.write_all(b"pipe payload\n").unwrap();
        drop(writer);

        let supervisor = InlineExecSupervisor::start_with_stdin(
            &std::env::current_exe().unwrap(),
            Stdio::from(reader),
            Stdio::inherit(),
            false,
            false,
        )
        .unwrap();
        let result = supervisor
            .run(
                owner.path(),
                &[
                    "/bin/sh".into(),
                    "-c".into(),
                    r#"IFS= read -r value; printf '%s' "$value" > "$OUTPUT_PATH""#.into(),
                ],
                &[("OUTPUT_PATH".into(), output.to_string_lossy().into_owned())],
                || Ok(()),
            )
            .unwrap();

        assert!(result.succeeded);
        assert_eq!(std::fs::read_to_string(output).unwrap(), "pipe payload");
    }

    #[test]
    fn preparation_start_keeps_child_stdin_null() {
        let owner = tempfile::tempdir().unwrap();
        let output = owner.path().join("stdin.txt");
        let result = start_helper()
            .run(
                owner.path(),
                &[
                    "/bin/sh".into(),
                    "-c".into(),
                    r#"IFS= read -r value; printf 'eof:%s' "$?" > "$OUTPUT_PATH""#.into(),
                ],
                &[("OUTPUT_PATH".into(), output.to_string_lossy().into_owned())],
                || Ok(()),
            )
            .unwrap();

        assert!(result.succeeded);
        assert_eq!(std::fs::read_to_string(output).unwrap(), "eof:1");
    }

    #[test]
    fn helper_removes_in_group_descendant_before_returning() {
        use std::time::Duration;

        let owner = tempfile::tempdir().unwrap();
        let output = owner.path().join("descendant.txt");
        let ready = owner.path().join("descendant-ready");
        let result = start_helper()
            .run(
                owner.path(),
                &[
                    "/bin/sh".into(),
                    "-c".into(),
                    "(printf x >> \"$OUTPUT_PATH\"; : > \"$READY_PATH\"; i=0; while [ \"$i\" -lt 500 ]; do printf x >> \"$OUTPUT_PATH\"; sleep 0.02; i=$((i + 1)); done) & i=0; while [ ! -e \"$READY_PATH\" ] && [ \"$i\" -lt 100 ]; do sleep 0.01; i=$((i + 1)); done; exit 0".into(),
                ],
                &[
                    ("OUTPUT_PATH".into(), output.to_string_lossy().into_owned()),
                    ("READY_PATH".into(), ready.to_string_lossy().into_owned()),
                ],
                || Ok(()),
            )
            .unwrap();

        assert!(result.succeeded);
        let bytes_after_return = std::fs::metadata(&output).unwrap().len();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(
            std::fs::metadata(output).unwrap().len(),
            bytes_after_return,
            "an in-group descendant kept writing after the helper returned"
        );
    }

    #[test]
    fn failed_cleanup_watcher_prevents_command_launch() {
        let owner = tempfile::tempdir().unwrap();
        let marker = owner.path().join("must-not-exist");
        let result = start_helper_with_watcher_failure().run(
            owner.path(),
            &[
                "/bin/sh".into(),
                "-c".into(),
                "printf launched > \"$MARKER_PATH\"".into(),
            ],
            &[("MARKER_PATH".into(), marker.to_string_lossy().into_owned())],
            || Ok(()),
        );

        assert!(
            matches!(
                &result,
                Err(InlineExecError::Setup(_)) | Err(InlineExecError::CommandOutcomeUnknown(_))
            ),
            "watcher failure should prevent a successful command launch: {result:?}"
        );
        assert!(
            !marker.exists(),
            "command launched without a cleanup watcher"
        );
    }

    #[test]
    fn post_launch_result_loss_is_not_reported_as_setup_failure() {
        let result = start_helper_with_post_launch_failure().run(
            Path::new("/"),
            &["/bin/sleep".into(), "30".into()],
            &[],
            || Ok(()),
        );

        assert!(matches!(
            result,
            Err(InlineExecError::CommandOutcomeUnknown(_))
        ));
    }

    #[test]
    fn ready_helper_waits_past_startup_timeout_for_admission() {
        use std::time::Duration;

        let supervisor = start_helper();
        std::thread::sleep(READY_TIMEOUT + Duration::from_millis(100));
        let result = supervisor
            .run(
                Path::new("/"),
                &["/bin/sh".into(), "-c".into(), "exit 0".into()],
                &[],
                || Ok(()),
            )
            .unwrap();

        assert!(result.succeeded);
    }

    #[test]
    fn idle_parent_disconnect_exits_helper_and_reaps_watcher() {
        use std::time::{Duration, Instant};

        let mut supervisor = start_helper();
        drop(supervisor.control.take());
        let child = supervisor.child.as_mut().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(None) => panic!("idle helper did not exit after parent disconnect"),
                Err(error) => panic!("could not reap idle helper: {error}"),
            }
        }
        supervisor.child.take();
        wait_process_group_absent(supervisor.process_group).unwrap();
        supervisor.terminalized = true;
    }

    #[test]
    fn unavailable_observation_write_does_not_replace_the_command_result() {
        let (_owner, store, receipt, target) =
            crate::store::guarded_exec::helper_observation_fixture();
        store.connection().execute_batch("BEGIN IMMEDIATE").unwrap();
        let result = start_helper()
            .with_observation(Some(target))
            .run(
                Path::new("/"),
                &["/bin/sh".into(), "-c".into(), "exit 7".into()],
                &[],
                || Ok(()),
            )
            .unwrap();
        store.connection().execute_batch("ROLLBACK").unwrap();
        assert_eq!(result.exit_code, Some(7));
        assert!(
            store
                .guarded_exec_receipt(1, &receipt)
                .unwrap()
                .unwrap()
                .helper_observation
                .is_none()
        );
    }

    #[test]
    fn direct_child_exit_is_persisted_before_parent_completion() {
        let (_owner, store, receipt, target) =
            crate::store::guarded_exec::helper_observation_fixture();
        let result = start_helper()
            .with_observation(Some(target))
            .run(
                Path::new("/"),
                &["/bin/sh".into(), "-c".into(), "exit 7".into()],
                &[],
                || Ok(()),
            )
            .unwrap();
        assert_eq!(result.exit_code, Some(7));
        let row = store.guarded_exec_receipt(1, &receipt).unwrap().unwrap();
        assert_eq!(row.phase, "running");
        let observed = row.helper_observation.unwrap();
        assert_eq!(observed.direct_child_outcome, "failed");
        assert_eq!(observed.exit_code, Some(7));
        assert_eq!(observed.process_group_cleanup, "unknown");
    }

    #[test]
    fn control_disconnect_stops_command_and_waits_for_group_cleanup() {
        use std::time::{Duration, Instant};

        let owner = tempfile::tempdir().unwrap();
        let output = owner.path().join("disconnected-descendant.txt");
        let (_db_owner, store, receipt, observation) =
            crate::store::guarded_exec::helper_observation_fixture();
        let mut supervisor = start_helper();
        write_frame_until(
            supervisor.control.as_mut().unwrap(),
            &ParentFrameRef::Run {
                cwd: &owner.path().canonicalize().unwrap(),
                command: &[
                    "/bin/sh".into(),
                    "-c".into(),
                    "(i=0; while [ \"$i\" -lt 500 ]; do printf x >> \"$OUTPUT_PATH\"; sleep 0.02; i=$((i + 1)); done) & wait".into(),
                ],
                environment: &[("OUTPUT_PATH".into(), output.to_string_lossy().into_owned())],
                observation: Some(&observation),
            },
            Instant::now() + READY_TIMEOUT,
        )
        .unwrap();
        let start_deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match std::fs::metadata(&output) {
                Ok(metadata) if metadata.len() > 0 => break,
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => panic!("cannot inspect descendant output: {error}"),
            }
            assert!(
                Instant::now() < start_deadline,
                "descendant writer did not start before control disconnect"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(supervisor.control.take());

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match supervisor.child.as_mut().unwrap().try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(None) => panic!("helper did not exit after control disconnect"),
                Err(error) => panic!("could not reap disconnected helper: {error}"),
            }
        }
        supervisor.child.take();
        wait_process_group_absent(supervisor.process_group).unwrap();
        supervisor.terminalized = true;

        let bytes_after_cleanup = std::fs::metadata(&output).unwrap().len();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(
            std::fs::metadata(output).unwrap().len(),
            bytes_after_cleanup,
            "the cleanup watcher left an in-group writer alive"
        );
        let row = store.guarded_exec_receipt(1, &receipt).unwrap().unwrap();
        assert_eq!(
            row.phase, "running",
            "the helper cannot complete the parent audit"
        );
        assert_eq!(row.command_outcome, "unknown");
        let observed = row
            .helper_observation
            .expect("caller loss must retain the direct-child cancellation observation");
        assert_eq!(observed.direct_child_outcome, "cancelled");
        assert_eq!(observed.process_group_cleanup, "unknown");
        assert_eq!(observed.ownership_audit, "not_run_by_helper");
    }

    #[test]
    fn malformed_reserved_protocol_fails_closed_before_routing() {
        assert_eq!(
            dispatch(&["--aethyme-inline-exec-supervisor-v1".into()]),
            Some(125)
        );
        assert_eq!(
            dispatch(&["--aethyme-inline-exec-supervisor-v2".into()]),
            Some(125)
        );
        assert_eq!(
            dispatch(&["--aethyme-inline-exec-supervisor-v3".into()]),
            Some(125)
        );
        assert_eq!(dispatch(&[FLAG.into(), "extra".into()]), Some(125));
        assert_eq!(dispatch(&["status".into()]), None);
    }

    #[test]
    fn command_start_wire_error_preserves_raw_os_and_non_os_details() {
        let raw = WireCommandStartError::capture(io::Error::from_raw_os_error(libc::ENOENT));
        let raw =
            serde_json::from_slice::<WireCommandStartError>(&serde_json::to_vec(&raw).unwrap())
                .unwrap()
                .into_io_error()
                .unwrap();
        assert_eq!(raw.raw_os_error(), Some(libc::ENOENT));
        assert_eq!(raw.kind(), io::ErrorKind::NotFound);

        let non_os = WireCommandStartError::capture(io::Error::new(
            io::ErrorKind::InvalidInput,
            "argument contains NUL",
        ));
        let non_os =
            serde_json::from_slice::<WireCommandStartError>(&serde_json::to_vec(&non_os).unwrap())
                .unwrap()
                .into_io_error()
                .unwrap();
        assert_eq!(non_os.raw_os_error(), None);
        assert_eq!(non_os.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(non_os.to_string(), "argument contains NUL");

        assert!(
            serde_json::from_str::<WireIoErrorKind>(r#"{"future_wire_tag":{}}"#).is_err(),
            "unknown wire tags must fail closed"
        );
    }

    #[test]
    fn idle_poll_timeout_does_not_limit_partial_frame_assembly() {
        use std::io::Write as _;
        use std::os::fd::AsRawFd as _;
        use std::time::{Duration, Instant};

        let (mut reader, mut writer) = std::os::unix::net::UnixStream::pair().unwrap();
        let payload = serialize_frame_payload(&HelperFrame::Ready).unwrap();
        let length = frame_length(&payload).unwrap();
        let mut encoded = Vec::with_capacity(8 + payload.len());
        encoded.extend_from_slice(FRAME_MAGIC);
        encoded.extend_from_slice(&length.to_be_bytes());
        encoded.extend_from_slice(&payload);

        // Queue the first byte before starting the reader, then wait until the
        // reader consumed it. The remaining bytes arrive after its 100 ms idle
        // poll interval but well within the fixed full-frame budget.
        writer.write_all(&encoded[..1]).unwrap();
        let remainder = encoded[1..].to_vec();
        let reader_fd = reader.as_raw_fd();
        let reader_thread = std::thread::spawn(move || {
            read_frame_timeout::<HelperFrame>(&mut reader, Duration::from_millis(100), None)
        });

        let consume_deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match poll_control(reader_fd, 0).unwrap() {
                ControlPoll::Pending => break,
                ControlPoll::Readable if Instant::now() < consume_deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                ControlPoll::Readable => panic!("reader did not consume the first frame byte"),
                ControlPoll::Writable | ControlPoll::Closed => {
                    panic!("unexpected reader socket state while consuming frame")
                }
            }
        }
        std::thread::sleep(Duration::from_millis(150));
        let delivery = writer.write_all(&remainder);
        let frame = reader_thread.join().unwrap();
        assert!(
            matches!(frame.as_ref(), Ok(Some(HelperFrame::Ready))),
            "reader rejected a delayed but valid frame: {frame:?}"
        );
        assert!(
            delivery.is_ok(),
            "writer could not deliver the delayed frame remainder: {delivery:?}"
        );
    }

    #[test]
    fn incomplete_partial_frame_hits_fixed_assembly_deadline() {
        use std::io::Write as _;
        use std::time::{Duration, Instant};

        let (mut reader, mut writer) = std::os::unix::net::UnixStream::pair().unwrap();
        let payload = serialize_frame_payload(&HelperFrame::Ready).unwrap();
        let length = frame_length(&payload).unwrap();
        let mut encoded = Vec::with_capacity(8 + payload.len());
        encoded.extend_from_slice(FRAME_MAGIC);
        encoded.extend_from_slice(&length.to_be_bytes());
        encoded.extend_from_slice(&payload);
        writer.write_all(&encoded[..1]).unwrap();

        let started = Instant::now();
        let error =
            read_frame_timeout::<HelperFrame>(&mut reader, Duration::from_millis(100), None)
                .unwrap_err();
        let elapsed = started.elapsed();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(
            elapsed >= FRAME_IO_TIMEOUT,
            "partial-frame deadline ended too early: {elapsed:?}"
        );
        assert!(
            elapsed < FRAME_IO_TIMEOUT + Duration::from_secs(5),
            "partial-frame deadline was not enforced promptly: {elapsed:?}"
        );
        // Keep the writer alive through the timeout so this exercises an
        // incomplete frame, not a peer disconnect.
        drop(writer);
    }

    #[test]
    fn frame_deadlines_cover_partial_reads_and_blocked_writes() {
        use std::io::Write as _;
        use std::os::fd::AsRawFd as _;
        use std::time::{Duration, Instant};

        let (mut reader, mut writer) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(
            read_frame_timeout::<HelperFrame>(&mut reader, Duration::from_millis(10), None)
                .unwrap()
                .is_none()
        );
        let payload = serialize_frame_payload(&HelperFrame::Ready).unwrap();
        let length = frame_length(&payload).unwrap();
        let mut encoded = Vec::with_capacity(8 + payload.len());
        encoded.extend_from_slice(FRAME_MAGIC);
        encoded.extend_from_slice(&length.to_be_bytes());
        encoded.extend_from_slice(&payload);
        let dripper = std::thread::spawn(move || {
            for byte in encoded {
                match writer.write_all(&[byte]) {
                    Ok(()) => std::thread::sleep(Duration::from_millis(15)),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
                        ) =>
                    {
                        return;
                    }
                    Err(error) => panic!("drip writer failed unexpectedly: {error}"),
                }
            }
        });
        let started = Instant::now();
        let error =
            read_frame_until::<HelperFrame>(&mut reader, started + Duration::from_millis(60))
                .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_millis(200));
        drop(reader);
        dripper.join().unwrap();

        let (mut blocked_writer, _receiver) = std::os::unix::net::UnixStream::pair().unwrap();
        let send_buffer: libc::c_int = 4096;
        // SAFETY: setsockopt reads the initialized integer and mutates only the
        // sender socket's bounded send-buffer option.
        let result = unsafe {
            libc::setsockopt(
                blocked_writer.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&send_buffer as *const libc::c_int).cast(),
                std::mem::size_of_val(&send_buffer) as libc::socklen_t,
            )
        };
        assert_eq!(result, 0, "could not set deterministic socket send buffer");
        let large_argument = "x".repeat(MAX_FRAME_BYTES - 256);
        let command = ["/bin/true".to_owned(), large_argument];
        let request = ParentFrameRef::Run {
            cwd: Path::new("/"),
            command: &command,
            environment: &[],
            observation: None,
        };
        let started = Instant::now();
        let error = write_frame_until(
            &mut blocked_writer,
            &request,
            started + Duration::from_millis(60),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_millis(200));

        let (mut slow_writer, mut slow_reader) = std::os::unix::net::UnixStream::pair().unwrap();
        // SAFETY: setsockopt reads the initialized integer and mutates only the
        // sender socket's bounded send-buffer option.
        let result = unsafe {
            libc::setsockopt(
                slow_writer.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&send_buffer as *const libc::c_int).cast(),
                std::mem::size_of_val(&send_buffer) as libc::socklen_t,
            )
        };
        assert_eq!(result, 0, "could not set slow-reader send buffer");
        let slow_drain = std::thread::spawn(move || {
            use std::io::Read as _;
            let mut chunk = [0u8; 1024];
            loop {
                match slow_reader.read(&mut chunk) {
                    Ok(0) => return,
                    Ok(_) => std::thread::sleep(Duration::from_millis(15)),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => panic!("slow frame reader failed unexpectedly: {error}"),
                }
            }
        });
        let started = Instant::now();
        let error = write_frame_until(
            &mut slow_writer,
            &request,
            started + Duration::from_millis(60),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_millis(200));
        drop(slow_writer);
        slow_drain.join().unwrap();
    }

    #[test]
    fn a_ping_to_a_helper_that_just_exited_leaves_its_result_readable() {
        use std::time::{Duration, Instant};

        let (mut parent, mut helper) = std::os::unix::net::UnixStream::pair().unwrap();
        let deadline = || Instant::now() + Duration::from_secs(5);
        assert_eq!(
            ping_helper(&mut parent, deadline()).unwrap(),
            Ping::Delivered
        );
        let _: ParentFrame = read_frame_until(&mut helper, deadline()).unwrap();

        write_frame(&mut helper, &HelperFrame::Exited { code: Some(7) }).unwrap();
        drop(helper);

        assert_eq!(
            ping_helper(&mut parent, deadline()).unwrap(),
            Ping::PeerClosed
        );
        assert!(matches!(
            read_frame_timeout(&mut parent, Duration::from_secs(5), None).unwrap(),
            Some(HelperFrame::Exited { code: Some(7) })
        ));
        // Nothing follows it, so a caller that reads on stops here.
        assert_eq!(
            read_frame_timeout::<HelperFrame>(&mut parent, Duration::from_secs(5), None)
                .map(|_| ())
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn heartbeat_failure_stops_descendant_writers_before_returning() {
        use std::time::{Duration, Instant};

        let owner = tempfile::tempdir().unwrap();
        let output = owner.path().join("heartbeat-descendant.txt");
        let mut ticks = 0;
        let result = start_helper().run(
            owner.path(),
            &[
                "/bin/sh".into(),
                "-c".into(),
                    "(i=0; while [ \"$i\" -lt 500 ]; do printf x >> \"$OUTPUT_PATH\"; sleep 0.02; i=$((i + 1)); done) & wait".into(),
            ],
            &[("OUTPUT_PATH".into(), output.to_string_lossy().into_owned())],
            || {
                ticks += 1;
                if ticks == 1 {
                    Ok(())
                } else {
                    let deadline = Instant::now() + Duration::from_secs(2);
                    loop {
                        match std::fs::metadata(&output) {
                            Ok(metadata) if metadata.len() > 0 => break,
                            Ok(_) => {}
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                            Err(error) => panic!("cannot inspect heartbeat output: {error}"),
                        }
                        if Instant::now() >= deadline {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(crate::PreparationError::LivenessDeadlineElapsed.into())
                }
            },
        );

        assert!(matches!(
            result,
            Err(InlineExecError::OperationAfterDispatch(_))
        ));
        let bytes_after_cleanup = std::fs::metadata(&output).unwrap().len();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(
            std::fs::metadata(output).unwrap().len(),
            bytes_after_cleanup,
            "a descendant writer survived heartbeat-triggered cleanup"
        );
    }
}
