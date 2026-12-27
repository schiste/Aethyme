//! Spawning the helper with its stdio.

use super::*;

impl InlineExecSupervisor {
    #[cfg(unix)]
    pub(super) fn start_with_stdio(
        executable: &Path,
        stdin: std::process::Stdio,
        stdout: std::process::Stdio,
        stderr: std::process::Stdio,
        fail_cleanup_watcher: bool,
        _fail_after_launch: bool,
    ) -> Result<Self, InlineExecError> {
        use std::os::unix::process::CommandExt as _;
        use std::process::Command;
        use std::time::Instant;

        if !cfg!(any(target_os = "linux", target_os = "macos")) {
            return Err(InlineExecError::Setup(io::Error::new(
                io::ErrorKind::Unsupported,
                "process supervision supports only macOS and Linux",
            )));
        }

        let (parent, child_socket) =
            std::os::unix::net::UnixStream::pair().map_err(InlineExecError::Setup)?;
        // Command's stdin/stdout/stderr setup runs before `pre_exec`; move both
        // endpoints above fd 3 so an initially closed standard descriptor
        // cannot be replaced with /dev/null or inherited stdio before dup2.
        let parent = move_control_fd_above_stdio(parent).map_err(InlineExecError::Setup)?;
        let child_socket =
            move_control_fd_above_stdio(child_socket).map_err(InlineExecError::Setup)?;
        parent
            .set_nonblocking(true)
            .map_err(InlineExecError::Setup)?;
        let child_fd = child_socket.as_raw_fd();
        let mut command = Command::new(executable);
        #[cfg(test)]
        {
            let selected = executable.canonicalize().map_err(InlineExecError::Setup)?;
            let test_binary = std::env::current_exe()
                .and_then(|path| path.canonicalize())
                .ok();
            if test_binary.as_deref() == Some(selected.as_path()) {
                command
                    .args([
                        "--exact",
                        "inline_exec_supervisor::tests::inline_helper_child_fixture",
                        "--nocapture",
                        "--quiet",
                    ])
                    .env("AETHYME_TEST_INLINE_EXEC_SUPERVISOR", "1");
                if fail_cleanup_watcher {
                    command.env("AETHYME_TEST_INLINE_FAIL_CLEANUP_WATCHER", "1");
                }
                if _fail_after_launch {
                    command.env("AETHYME_TEST_INLINE_FAIL_AFTER_LAUNCH", "1");
                }
            } else {
                if fail_cleanup_watcher {
                    return Err(InlineExecError::Setup(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "watcher failure injection requires the unit-test helper binary",
                    )));
                }
                command.arg(FLAG);
            }
        }
        #[cfg(not(test))]
        {
            if fail_cleanup_watcher {
                return Err(InlineExecError::Setup(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "watcher failure injection is test-only",
                )));
            }
            command.arg(FLAG);
        }
        command
            .stdin(stdin)
            .stdout(stdout)
            .stderr(stderr)
            .process_group(0);
        // SAFETY: the child-side stream is created before spawn. The hook uses
        // only dup2/fcntl syscalls, and retains no Rust state or locks.
        unsafe {
            command.pre_exec(move || {
                if child_fd != 3 && libc::dup2(child_fd, 3) < 0 {
                    return Err(io::Error::last_os_error());
                }
                let flags = libc::fcntl(3, libc::F_GETFD);
                if flags < 0 || libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn().map_err(InlineExecError::Setup)?;
        drop(child_socket);
        let process_group = match i32::try_from(child.id()) {
            Ok(process_group) => process_group,
            Err(_) => {
                let mut child = child;
                if let Err(error) = child.kill() {
                    crate::warn_unrecorded(
                        "stop helper with an invalid process id",
                        Err::<(), _>(error),
                    );
                }
                if let Err(error) = child.wait() {
                    crate::warn_unrecorded(
                        "reap helper with an invalid process id",
                        Err::<(), _>(error),
                    );
                }
                return Err(InlineExecError::Setup(io::Error::other(
                    "helper process id is out of range",
                )));
            }
        };
        let mut supervisor = Self {
            child: Some(child),
            control: Some(parent),
            process_group,
            terminalized: false,
            observation: None,
            artifact_use: None,
        };
        let ready = read_frame_until(
            supervisor
                .control
                .as_mut()
                .expect("control stream is present"),
            Instant::now() + READY_TIMEOUT,
        );
        match ready {
            Ok(HelperFrame::Ready) => Ok(supervisor),
            Ok(frame) => {
                let detail = format!("unexpected helper readiness frame: {frame:?}");
                supervisor
                    .terminate_and_verify()
                    .map_err(InlineExecError::CleanupUnknown)?;
                Err(InlineExecError::Setup(io::Error::other(detail)))
            }
            Err(error) => {
                let detail = format!("helper did not become ready: {error}");
                supervisor
                    .terminate_and_verify()
                    .map_err(InlineExecError::CleanupUnknown)?;
                Err(InlineExecError::Setup(io::Error::other(detail)))
            }
        }
    }
}
