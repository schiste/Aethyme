//! The supervised run of one command.

use super::*;

impl InlineExecSupervisor {
    #[cfg(unix)]
    pub(crate) fn run_with_timeout_and_dispatch<F, D>(
        mut self,
        cwd: &Path,
        command: &[String],
        environment: &[(String, String)],
        command_timeout: Option<std::time::Duration>,
        mut heartbeat: F,
        mut dispatch: D,
    ) -> Result<CommandResult, InlineExecError>
    where
        F: FnMut() -> Result<(), crate::BrokerOpError>,
        D: FnMut(CommandDispatchState),
    {
        use std::time::{Duration, Instant};

        if command.is_empty() || command[0].is_empty() {
            let cleanup = self.terminate_not_started_and_verify();
            if cleanup.is_ok() {
                dispatch(CommandDispatchState::NotStarted);
            }
            return match cleanup {
                Ok(()) => Err(InlineExecError::Setup(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "supervised command argv is empty",
                ))),
                Err(reason) => Err(InlineExecError::CleanupUnknown(reason)),
            };
        }
        validate_environment(environment).map_err(|error| {
            let cleanup = self.terminate_not_started_and_verify();
            if cleanup.is_ok() {
                dispatch(CommandDispatchState::NotStarted);
            }
            match cleanup {
                Ok(()) => InlineExecError::Setup(error),
                Err(reason) => InlineExecError::CleanupUnknown(reason),
            }
        })?;
        let cwd = cwd.canonicalize().map_err(|error| {
            let cleanup = self.terminate_not_started_and_verify();
            if cleanup.is_ok() {
                dispatch(CommandDispatchState::NotStarted);
            }
            match cleanup {
                Ok(()) => InlineExecError::Setup(error),
                Err(reason) => InlineExecError::CleanupUnknown(reason),
            }
        })?;
        let request = ParentFrameRef::Run {
            cwd: &cwd,
            command,
            environment,
            observation: self.observation.as_ref(),
        };
        if let Some(producer) = self.artifact_use.as_mut() {
            let child = self.child.as_ref().ok_or_else(|| {
                InlineExecError::CleanupUnknown(
                    "helper child handle disappeared before command admission".into(),
                )
            })?;
            if let Err(error) = producer.mark_process_started(child, self.process_group) {
                let cleanup = self.terminate_and_verify();
                return match cleanup {
                    Ok(()) => Err(InlineExecError::Setup(error)),
                    Err(reason) => Err(InlineExecError::CleanupUnknown(reason)),
                };
            }
        }
        if let Err(error) = write_frame_until(
            self.control.as_mut().expect("control stream is present"),
            &request,
            Instant::now() + READY_TIMEOUT,
        ) {
            // The helper may have received a complete request before the
            // control channel failed. Preserve outcome-unknown semantics;
            // terminate_and_verify settles the durable marker only after the
            // owned helper exits and its original process group is absent.
            let cleanup = self.terminate_and_verify();
            return match cleanup {
                Ok(()) => Err(InlineExecError::CommandOutcomeUnknown(format!(
                    "command admission channel failed after dispatch may have occurred: {error}"
                ))),
                Err(reason) => Err(InlineExecError::CleanupUnknown(reason)),
            };
        }

        let command_deadline = command_timeout.map(|timeout| Instant::now() + timeout);
        let mut next_ping = Some(Instant::now() + Duration::from_secs(1));
        let mut command_started = false;
        loop {
            if command_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return self.timed_out_result(command_started);
            }
            if let Err(error) = heartbeat() {
                if command_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return self.timed_out_result(command_started);
                }
                let cleanup = self.abort_and_verify();
                return match cleanup {
                    Ok(()) => Err(InlineExecError::OperationAfterDispatch(error)),
                    Err(reason) => Err(InlineExecError::CleanupUnknown(reason)),
                };
            }
            if command_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return self.timed_out_result(command_started);
            }
            let now = Instant::now();
            let read_timeout = command_deadline.map_or(Duration::from_millis(200), |deadline| {
                deadline
                    .saturating_duration_since(now)
                    .min(Duration::from_millis(200))
            });
            let frame = match read_frame_timeout(
                self.control.as_mut().expect("control stream is present"),
                read_timeout,
                command_deadline,
            ) {
                Ok(Some(frame)) => frame,
                Ok(None) => {
                    if command_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        return self.timed_out_result(command_started);
                    }
                    if next_ping.is_some_and(|due| Instant::now() >= due) {
                        let ping_deadline = Instant::now() + Duration::from_secs(1);
                        let write_deadline = command_deadline
                            .map_or(ping_deadline, |deadline| deadline.min(ping_deadline));
                        next_ping = match ping_helper(
                            self.control.as_mut().expect("control stream is present"),
                            write_deadline,
                        ) {
                            Ok(Ping::Delivered) => Some(Instant::now() + Duration::from_secs(1)),
                            // Read on: the next read returns the helper's last
                            // frame, or the end of the stream when it left none.
                            Ok(Ping::PeerClosed) => None,
                            Err(error) => {
                                if command_deadline
                                    .is_some_and(|deadline| Instant::now() >= deadline)
                                {
                                    return self.timed_out_result(command_started);
                                }
                                let cleanup = self.terminate_and_verify();
                                return match cleanup {
                                    Ok(()) => Err(InlineExecError::CommandOutcomeUnknown(format!(
                                        "could not keep the execution control channel alive: {error}"
                                    ))),
                                    Err(reason) => Err(InlineExecError::CleanupUnknown(reason)),
                                };
                            }
                        };
                    }
                    continue;
                }
                Err(error) => {
                    if command_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        return self.timed_out_result(command_started);
                    }
                    let cleanup = self.terminate_and_verify();
                    return match cleanup {
                        Ok(()) => Err(InlineExecError::CommandOutcomeUnknown(format!(
                            "could not read the command result after dispatch: {error}"
                        ))),
                        Err(reason) => Err(InlineExecError::CleanupUnknown(reason)),
                    };
                }
            };
            return match frame {
                HelperFrame::Started if !command_started => {
                    command_started = true;
                    dispatch(CommandDispatchState::Started);
                    continue;
                }
                HelperFrame::Started => {
                    self.terminate_and_verify()
                        .map_err(InlineExecError::CleanupUnknown)?;
                    Err(InlineExecError::CommandOutcomeUnknown(
                        "helper reported command start more than once".into(),
                    ))
                }
                HelperFrame::Exited { code } => {
                    self.terminate_and_verify()
                        .map_err(InlineExecError::CleanupUnknown)?;
                    if command_started {
                        Ok(CommandResult {
                            exit_code: code,
                            succeeded: code == Some(0),
                            termination: CommandTermination::Exited,
                            command_started: true,
                        })
                    } else {
                        Err(InlineExecError::CommandOutcomeUnknown(
                            "helper reported command exit without a start confirmation".into(),
                        ))
                    }
                }
                HelperFrame::CommandStartFailed { error } => {
                    self.terminate_and_verify()
                        .map_err(InlineExecError::CleanupUnknown)?;
                    if command_started {
                        return Err(InlineExecError::CommandOutcomeUnknown(
                            "helper reported command-start failure after start confirmation".into(),
                        ));
                    }
                    dispatch(CommandDispatchState::NotStarted);
                    match error.into_io_error() {
                        Ok(error) => Err(InlineExecError::CommandStart(error)),
                        Err(error) => Err(InlineExecError::CommandOutcomeUnknown(format!(
                            "helper returned invalid command-start error details: {error}"
                        ))),
                    }
                }
                HelperFrame::Failed { reason } => {
                    self.terminate_not_started_and_verify()
                        .map_err(InlineExecError::CleanupUnknown)?;
                    if command_started {
                        return Err(InlineExecError::CommandOutcomeUnknown(format!(
                            "helper reported a setup failure after start confirmation: {reason}"
                        )));
                    }
                    dispatch(CommandDispatchState::NotStarted);
                    Err(InlineExecError::Setup(io::Error::other(reason)))
                }
                HelperFrame::ExecutionUnknown { reason } => {
                    self.terminate_and_verify()
                        .map_err(InlineExecError::CleanupUnknown)?;
                    Err(InlineExecError::CommandOutcomeUnknown(reason))
                }
                HelperFrame::Aborted | HelperFrame::Ready => {
                    self.terminate_and_verify()
                        .map_err(InlineExecError::CleanupUnknown)?;
                    Err(InlineExecError::CommandOutcomeUnknown(
                        "helper returned an invalid command response after dispatch".into(),
                    ))
                }
            };
        }
    }
}
