//! The helper process.

use super::*;

#[cfg(unix)]
pub(super) fn run_helper() -> io::Result<u8> {
    use std::os::fd::AsRawFd as _;
    use std::process::{Command, Stdio};

    close_unrelated_descriptors(3)?;
    let raw_control = 3;
    validate_control_socket(raw_control)?;
    // SAFETY: fd 3 was validated as a connected Unix stream socket, and
    // F_GETFD only reads its descriptor flags.
    let flags = unsafe { libc::fcntl(raw_control, libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd 3 is still the validated, owned control socket; F_SETFD
    // updates only its close-on-exec flag.
    if unsafe { libc::fcntl(raw_control, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd 3 is installed by the parent pre-exec hook as the unique
    // control endpoint. Ownership moves to this UnixStream exactly once.
    let mut control = unsafe { std::os::unix::net::UnixStream::from_raw_fd(raw_control) };
    // The helper never passes its parent control channel to a command or watcher.
    let mut watcher = crate::agent_supervisor::start_cleanup_watcher_for_inline()?;
    #[cfg(test)]
    if std::env::var_os("AETHYME_TEST_INLINE_FAIL_CLEANUP_WATCHER").is_some() {
        if let Err(error) = watcher.kill() {
            crate::warn_unrecorded("stop injected process cleanup watcher", Err::<(), _>(error));
        }
        if let Err(error) = watcher.wait() {
            crate::warn_unrecorded("reap injected process cleanup watcher", Err::<(), _>(error));
        }
    }
    write_frame(&mut control, &HelperFrame::Ready)?;
    let request: ParentFrame = loop {
        if !matches!(watcher.try_wait(), Ok(None)) {
            write_frame(
                &mut control,
                &HelperFrame::Failed {
                    reason: "cleanup watcher exited while awaiting command admission".into(),
                },
            )?;
            return Ok(125);
        }
        match poll_control(control.as_raw_fd(), 100)? {
            ControlPoll::Readable => {
                break read_frame_until(&mut control, std::time::Instant::now() + READY_TIMEOUT)?;
            }
            ControlPoll::Closed => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "parent closed the command channel before admission",
                ));
            }
            ControlPoll::Pending => {}
            ControlPoll::Writable => {
                return Err(io::Error::other(
                    "command-channel read poll returned writable readiness",
                ));
            }
        }
    };
    let ParentFrame::Run {
        cwd,
        command,
        environment,
        observation,
    } = request
    else {
        write_frame(
            &mut control,
            &HelperFrame::Failed {
                reason: "expected a single Run request after readiness".into(),
            },
        )?;
        return Ok(125);
    };
    if command.is_empty()
        || command[0].is_empty()
        || !cwd.is_absolute()
        || validate_environment(&environment).is_err()
    {
        write_frame(
            &mut control,
            &HelperFrame::Failed {
                reason: "invalid bounded command request".into(),
            },
        )?;
        return Ok(125);
    }
    let cwd = match cwd.canonicalize() {
        Ok(path) if path.is_dir() => path,
        Ok(_) => {
            write_frame(
                &mut control,
                &HelperFrame::Failed {
                    reason: "command working directory is not a directory".into(),
                },
            )?;
            return Ok(125);
        }
        Err(error) => {
            write_frame(
                &mut control,
                &HelperFrame::Failed {
                    reason: format!("cannot validate command working directory: {error}"),
                },
            )?;
            return Ok(125);
        }
    };
    let mut child_command = Command::new(&command[0]);
    child_command
        .args(&command[1..])
        .current_dir(cwd)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .envs(
            environment
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
        );
    if !matches!(watcher.try_wait(), Ok(None)) {
        write_frame(
            &mut control,
            &HelperFrame::Failed {
                reason: "cleanup watcher exited before command launch".into(),
            },
        )?;
        return Ok(125);
    }
    // Commands inherit this helper's process group. The cleanup watcher remains
    // in that same group and removes ordinary descendants after helper exit.
    let mut child = match child_command.spawn() {
        Ok(child) => child,
        Err(error) => {
            write_frame(
                &mut control,
                &HelperFrame::CommandStartFailed {
                    error: WireCommandStartError::capture(error),
                },
            )?;
            return Ok(125);
        }
    };
    if let Err(error) = write_frame(&mut control, &HelperFrame::Started) {
        stop_owned_command(&mut child);
        observe_direct_child(observation.as_ref(), &mut child, true);
        if let Err(cleanup_error) = terminate_owned_group_from_live_helper() {
            crate::warn_unrecorded(
                "stop command after start confirmation could not be delivered",
                Err::<(), _>(cleanup_error),
            );
        }
        return Err(error);
    }
    #[cfg(test)]
    if std::env::var_os("AETHYME_TEST_INLINE_FAIL_AFTER_LAUNCH").is_some() {
        std::thread::sleep(std::time::Duration::from_millis(100));
        stop_owned_command(&mut child);
        observe_direct_child(observation.as_ref(), &mut child, true);
        write_frame(
            &mut control,
            &HelperFrame::ExecutionUnknown {
                reason: "injected post-launch result loss".into(),
            },
        )?;
        return Ok(125);
    }
    loop {
        if !matches!(watcher.try_wait(), Ok(None)) {
            stop_owned_command(&mut child);
            observe_direct_child(observation.as_ref(), &mut child, true);
            if let Err(error) = write_frame(
                &mut control,
                &HelperFrame::ExecutionUnknown {
                    reason: "cleanup watcher exited before command cleanup was verified".into(),
                },
            ) {
                crate::warn_unrecorded(
                    "report process cleanup watcher failure",
                    Err::<(), _>(error),
                );
            }
            terminate_owned_group_from_live_helper()?;
            return Ok(125);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                observe_direct_child(observation.as_ref(), &mut child, false);
                write_frame(
                    &mut control,
                    &HelperFrame::Exited {
                        code: status.code(),
                    },
                )?;
                return Ok(0);
            }
            Ok(None) => {}
            Err(error) => {
                stop_owned_command(&mut child);
                observe_direct_child(observation.as_ref(), &mut child, true);
                write_frame(
                    &mut control,
                    &HelperFrame::ExecutionUnknown {
                        reason: format!("cannot inspect command status: {error}"),
                    },
                )?;
                return Ok(125);
            }
        }
        let parent_frame = match read_frame_timeout::<ParentFrame>(
            &mut control,
            std::time::Duration::from_millis(100),
            None,
        ) {
            Ok(frame) => frame,
            Err(error) => {
                stop_owned_command(&mut child);
                observe_direct_child(observation.as_ref(), &mut child, true);
                return Err(error);
            }
        };
        if let Some(parent_frame) = parent_frame {
            match parent_frame {
                ParentFrame::Ping => {}
                ParentFrame::Abort => {
                    stop_owned_command(&mut child);
                    observe_direct_child(observation.as_ref(), &mut child, true);
                    write_frame(&mut control, &HelperFrame::Aborted)?;
                    return Ok(125);
                }
                ParentFrame::Run { .. } => {
                    stop_owned_command(&mut child);
                    observe_direct_child(observation.as_ref(), &mut child, true);
                    write_frame(
                        &mut control,
                        &HelperFrame::ExecutionUnknown {
                            reason: "received a second Run request".into(),
                        },
                    )?;
                    return Ok(125);
                }
            }
        }
    }
}
