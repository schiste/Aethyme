//! Choosing the mode and output handling of a guarded command.

use super::*;

impl Broker {
    pub(super) fn guarded_exec_with_env_heartbeat_and_mode<F, M>(
        &mut self,
        session_id: i64,
        command: &[String],
        environment: &[(String, String)],
        heartbeat: F,
        select_mode: M,
    ) -> Result<GuardedExecReport, BrokerOpError>
    where
        F: FnMut() -> Result<(), BrokerOpError>,
        M: FnOnce() -> crate::inline_exec_supervisor::GenericExecMode,
    {
        self.guarded_exec_with_env_heartbeat_mode_and_output(
            session_id,
            command,
            environment,
            heartbeat,
            select_mode,
            GuardedExecOptions {
                stdout: std::process::Stdio::inherit(),
                supervised_timeout: crate::inline_exec_supervisor::DEFAULT_GUARDED_EXEC_TIMEOUT,
                record_receipt: false,
            },
        )
        .map(|(report, _, _)| report)
    }

    pub(super) fn guarded_exec_with_env_heartbeat_mode_and_output<F, M>(
        &mut self,
        session_id: i64,
        command: &[String],
        environment: &[(String, String)],
        mut heartbeat: F,
        select_mode: M,
        output: GuardedExecOptions,
    ) -> Result<(GuardedExecReport, Option<String>, Option<bool>), BrokerOpError>
    where
        F: FnMut() -> Result<(), BrokerOpError>,
        M: FnOnce() -> crate::inline_exec_supervisor::GenericExecMode,
    {
        let GuardedExecOptions {
            stdout,
            supervised_timeout,
            record_receipt,
        } = output;
        let supervisor_executable = self.agent_supervisor_executable.clone();
        let scratch = self.session_scratch_environment(session_id);
        // Held until the command has ended: dropping it ends the run.
        let command_temp = self.command_temp_for_session(session_id);
        let temp_environment = command_temp
            .as_ref()
            .map(crate::command_temp::CommandTemp::environment)
            .unwrap_or_default();
        let node_environment = crate::node_compile_cache::environment_for_session(session_id);
        let result = self.guarded_exec_with_runner(
            session_id,
            command,
            record_receipt,
            move |session, observation, artifact_use, dispatch| {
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
                execution_environment.extend(scratch);
                execution_environment.extend(node_environment);
                execution_environment.extend(temp_environment);
                execution_environment.extend_from_slice(environment);

                let result = match select_mode() {
                    crate::inline_exec_supervisor::GenericExecMode::Supervised => {
                        let executable = match crate::agent_supervisor::resolve_executable(
                            supervisor_executable.as_deref(),
                        ) {
                            Ok(executable) => executable,
                            Err(source) => {
                                dispatch(GuardedExecDispatchEvent::NotStarted);
                                return Err(BrokerOpError::Spawn {
                                    command: command.join(" "),
                                    source,
                                });
                            }
                        };
                        let supervisor = match crate::inline_exec_supervisor::InlineExecSupervisor::start_inheriting_stdin(
                            &executable,
                            stdout,
                        ) {
                            Ok(supervisor) => supervisor,
                            Err(error) => {
                                dispatch(GuardedExecDispatchEvent::NotStarted);
                                return Err(map_guarded_exec_supervisor_error(
                                    session_id, command, error,
                                ));
                            }
                        };
                        let result = match supervisor
                            .with_observation(observation)
                            .with_artifact_use(artifact_use.take())
                            .run_with_timeout_and_dispatch(
                            Path::new(&session.worktree_path),
                            command,
                            &execution_environment,
                            Some(supervised_timeout),
                            &mut heartbeat,
                            |state| match state {
                                crate::inline_exec_supervisor::CommandDispatchState::Started => {
                                    dispatch(GuardedExecDispatchEvent::Started)
                                }
                                crate::inline_exec_supervisor::CommandDispatchState::NotStarted => {
                                    dispatch(GuardedExecDispatchEvent::NotStarted)
                                }
                            },
                        ) {
                            Ok(result) => result,
                            Err(error) => {
                                match &error {
                                    crate::inline_exec_supervisor::InlineExecError::CleanupUnknown(_) => {
                                        dispatch(GuardedExecDispatchEvent::OutcomeUnknown("unknown"));
                                    }
                                    crate::inline_exec_supervisor::InlineExecError::CommandOutcomeUnknown(_)
                                    | crate::inline_exec_supervisor::InlineExecError::OperationAfterDispatch(_) => {
                                        dispatch(GuardedExecDispatchEvent::OutcomeUnknown("verified"));
                                    }
                                    crate::inline_exec_supervisor::InlineExecError::Setup(_)
                                    | crate::inline_exec_supervisor::InlineExecError::CommandStart(_) => {}
                                }
                                return Err(map_guarded_exec_supervisor_error(
                                    session_id, command, error,
                                ));
                            }
                        };
                        GuardedCommandResult {
                            exit_code: result.exit_code,
                            succeeded: result.succeeded,
                            timed_out: result.termination
                                == crate::inline_exec_supervisor::CommandTermination::TimedOut,
                            command_started: result.command_started,
                            process_group_cleanup: "verified",
                        }
                    }
                    crate::inline_exec_supervisor::GenericExecMode::Legacy(reason) => {
                        eprintln!(
                            "warning: guarded exec for session {session_id} is using the legacy unsupervised runner ({reason}); descendant cleanup is not verified"
                        );
                        let mut child = Command::new(&command[0]);
                        child
                            .args(&command[1..])
                            .current_dir(&session.worktree_path)
                            .stdout(stdout);
                        for (name, value) in &execution_environment {
                            child.env(name, value);
                        }
                        let mut child = match child.spawn() {
                            Ok(child) => child,
                            Err(source) => {
                                dispatch(GuardedExecDispatchEvent::NotStarted);
                                return Err(exec_command_spawn_error(command, source));
                            }
                        };
                        dispatch(GuardedExecDispatchEvent::Started);
                        let status = loop {
                            match child.try_wait() {
                                Ok(Some(status)) => break status,
                                Ok(None) => {}
                                Err(source) => {
                                    dispatch(GuardedExecDispatchEvent::OutcomeUnknown(
                                        "unverified",
                                    ));
                                    return Err(BrokerOpError::Spawn {
                                        command: command.join(" "),
                                        source,
                                    });
                                }
                            }
                            if let Err(error) = heartbeat() {
                                if let Err(cleanup_error) = child.kill() {
                                    crate::warn_unrecorded(
                                        "stop guarded command after heartbeat failure",
                                        Err::<(), _>(cleanup_error),
                                    );
                                }
                                if let Err(cleanup_error) = child.wait() {
                                    crate::warn_unrecorded(
                                        "reap guarded command after heartbeat failure",
                                        Err::<(), _>(cleanup_error),
                                    );
                                }
                                dispatch(GuardedExecDispatchEvent::OutcomeUnknown(
                                    "unverified",
                                ));
                                return Err(error);
                            }
                            std::thread::sleep(std::time::Duration::from_millis(200));
                        };
                        GuardedCommandResult {
                            exit_code: status.code(),
                            succeeded: status.success(),
                            timed_out: false,
                            command_started: true,
                            process_group_cleanup: "unverified",
                        }
                    }
                };
                Ok(result)
            },
        );
        self.finish_command_temp(session_id, command_temp);
        result
    }
}
