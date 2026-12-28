//! Guarded execution of preparation steps under a supervisor.

use super::*;

impl Broker {
    /// Forward the stdout of preparation steps to stderr, for a caller whose
    /// own stdout must hold one JSON document.
    pub(crate) fn keep_stdout_for_preparation_report(&mut self) {
        self.preparation_stdout = crate::preparation::step_output::Forward::Stderr;
    }

    /// The helper for one preparation step, with the step's stdout and
    /// stderr captured (forwarded as before, their tails kept) when the pipes
    /// could be opened.
    pub(crate) fn start_preparation_exec_supervisor(
        &self,
    ) -> Result<
        (
            crate::inline_exec_supervisor::InlineExecSupervisor,
            Option<crate::preparation::step_output::Capture>,
        ),
        BrokerOpError,
    > {
        let executable = crate::agent_supervisor::resolve_executable(
            self.agent_supervisor_executable.as_deref(),
        )
        .map_err(|error| crate::PreparationError::SupervisorUnavailable {
            reason: error.to_string(),
        })?;
        let (capture, started) =
            match crate::preparation::step_output::start(self.preparation_stdout) {
                Ok((capture, ends)) => (
                    Some(capture),
                    crate::inline_exec_supervisor::InlineExecSupervisor::start_capturing(
                        &executable,
                        ends.stdout,
                        ends.stderr,
                    ),
                ),
                Err(_) => {
                    crate::phase_telemetry::add(
                        "preparation_step_output_uncaptured",
                        std::time::Duration::ZERO,
                    );
                    let started = match self.preparation_stdout {
                        crate::preparation::step_output::Forward::Stdout => {
                            crate::inline_exec_supervisor::InlineExecSupervisor::start(&executable)
                        }
                        crate::preparation::step_output::Forward::Stderr => {
                            crate::inline_exec_supervisor::InlineExecSupervisor::start_capturing(
                                &executable,
                                std::io::stderr().into(),
                                std::process::Stdio::inherit(),
                            )
                        }
                    };
                    (None, started)
                }
            };
        started.map(|supervisor| (supervisor, capture)).map_err(|error| {
            match error {
                crate::inline_exec_supervisor::InlineExecError::CleanupUnknown(reason) => {
                    crate::PreparationError::SupervisorUnavailable {
                        reason: format!("startup helper cleanup could not be verified: {reason}"),
                    }
                    .into()
                }
                crate::inline_exec_supervisor::InlineExecError::CommandOutcomeUnknown(reason) => {
                    crate::PreparationError::SupervisorUnavailable {
                        reason: format!("unexpected startup-helper result state: {reason}"),
                    }
                    .into()
                }
                crate::inline_exec_supervisor::InlineExecError::OperationAfterDispatch(error) => {
                    crate::PreparationError::SupervisorUnavailable {
                        reason: format!(
                            "unexpected post-dispatch supervisor state while starting helper: {error}"
                        ),
                    }
                    .into()
                }
                crate::inline_exec_supervisor::InlineExecError::Setup(error) => {
                    crate::PreparationError::SupervisorUnavailable {
                        reason: error.to_string(),
                    }
                    .into()
                }
                crate::inline_exec_supervisor::InlineExecError::CommandStart(error) => {
                    crate::PreparationError::SupervisorUnavailable {
                        reason: error.to_string(),
                    }
                    .into()
                }
            }
        })
    }

    pub(crate) fn guarded_preparation_exec_with_supervisor<F>(
        &mut self,
        session_id: i64,
        command: &[String],
        environment: &[(String, String)],
        supervisor: crate::inline_exec_supervisor::InlineExecSupervisor,
        heartbeat: F,
    ) -> Result<GuardedExecReport, BrokerOpError>
    where
        F: FnMut() -> Result<(), BrokerOpError>,
    {
        if command.is_empty() {
            return Err(BrokerOpError::MissingExecCommand);
        }
        let mut execution_environment = vec![
            (
                "AETHYME_BROKER_SESSION_ID".to_owned(),
                session_id.to_string(),
            ),
            (
                "AETHYME_GATE_WORKER_ID".to_owned(),
                format!("s{session_id}-exec"),
            ),
            (
                "AETHYME_TEST_DB_SUFFIX".to_owned(),
                format!("s{session_id}-exec"),
            ),
        ];
        execution_environment.extend(self.session_scratch_environment(session_id));
        // Held until the step has ended: dropping it ends the run.
        let command_temp = self.command_temp_for_session(session_id);
        execution_environment.extend(crate::node_compile_cache::environment_for_session(
            session_id,
        ));
        if let Some(temp) = &command_temp {
            execution_environment.extend(temp.environment());
        }
        execution_environment.extend_from_slice(environment);
        let result = self
            .guarded_exec_with_runner(
                session_id,
                command,
                false,
                move |session, _observation, artifact_use, _dispatch| {
                    let result = supervisor
                        .with_artifact_use(artifact_use.take())
                        .run(
                            Path::new(&session.worktree_path),
                            command,
                            &execution_environment,
                            heartbeat,
                        )
                        .map_err(|error| {
                            map_preparation_exec_supervisor_error(session_id, command, error)
                        })?;
                    Ok(GuardedCommandResult {
                        exit_code: result.exit_code,
                        succeeded: result.succeeded,
                        timed_out: result.termination
                            == crate::inline_exec_supervisor::CommandTermination::TimedOut,
                        command_started: result.command_started,
                        process_group_cleanup: "verified",
                    })
                },
            )
            .map(|(report, _, _)| report);
        self.finish_command_temp(session_id, command_temp);
        result
    }
}
