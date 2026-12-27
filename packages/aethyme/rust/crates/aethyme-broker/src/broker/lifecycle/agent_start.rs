//! Starting an agent and registering its session.

use super::*;

impl Broker {
    pub(crate) fn start_agent_report_with_context_timed(
        &mut self,
        task: &str,
        command: &str,
        agent_identity: Option<&str>,
        context: SessionContext,
        explicit_base: Option<&str>,
    ) -> Result<TimedStartReport<StartAgentReport>, BrokerOpError> {
        crate::agent_supervisor::ensure_supported().map_err(|source| BrokerOpError::Spawn {
            command: command.to_owned(),
            source,
        })?;
        crate::agent_supervisor::resolve_executable(self.agent_supervisor_executable.as_deref())
            .map_err(|source| BrokerOpError::Spawn {
                command: command.to_owned(),
                source,
            })?;
        let context = self.session_context(context);
        let CreatedSessionWorktree {
            mut phase_timings_ms,
            slug,
            branch,
            start_base,
            worktree,
            worktree_placement,
            selected_promote_branch,
            reservation,
        } =
            self.create_session_worktree(task, context.short_name.as_deref(), explicit_base, &[])?;
        // Until this start's row and reports are done, inline nonblocking
        // lifecycle claims stay "busy", as when start held the lock throughout.
        let _decline_inline_claims = crate::file_lock::DeclineNonblockingLifecycleClaims::enter();
        let agent_setup_started = std::time::Instant::now();
        let base = start_base.commit.clone();
        let base_observation = crate::broker::SessionBaseObservation::from_start_base(
            &start_base,
            selected_promote_branch,
        );
        let worktree_path = worktree.root().to_path_buf();
        let worktree_instance_witness = capture_spawned_worktree_instance_witness(&worktree);
        let repository_contract = match self.capture_repository_contract(&worktree_path, false) {
            Ok(contract) => contract,
            Err(error) => {
                return Err(start_agent_setup_failure(
                    &self.repo,
                    &worktree_path,
                    &branch,
                    &base,
                    None,
                    error,
                ));
            }
        };

        let log_dir = self.main_root.join(".aethyme/logs");
        let (created_log, log_file) = match create_agent_log(&log_dir, &slug) {
            Ok(log) => log,
            Err(error) => {
                return Err(start_agent_setup_failure(
                    &self.repo,
                    &worktree_path,
                    &branch,
                    &base,
                    None,
                    error,
                ));
            }
        };
        let log_path = created_log.path.clone();
        let log_clone = match log_file.try_clone() {
            Ok(log) => log,
            Err(source) => {
                let error = BrokerOpError::Store(BrokerError::Io {
                    path: log_path.clone(),
                    source,
                });
                return Err(start_agent_setup_failure(
                    &self.repo,
                    &worktree_path,
                    &branch,
                    &base,
                    Some(&created_log),
                    error,
                ));
            }
        };

        let agent_execution_started = std::time::Instant::now();
        let agent_execution_span = crate::phase_telemetry::span("agent_execution_start");
        let mut agent =
            match spawn_blocked_agent(command, &worktree_path, log_file, log_clone, Some(self)) {
                Ok(agent) => agent,
                Err(error) => {
                    return Err(start_agent_setup_failure(
                        &self.repo,
                        &worktree_path,
                        &branch,
                        &base,
                        Some(&created_log),
                        error,
                    ));
                }
            };
        let pid = agent.pid();
        let worktree_path_string = worktree_path.to_string_lossy().into_owned();
        let log_path_string = log_path.to_string_lossy().into_owned();
        let registration = self
            .store
            .register_spawned_session_with_context_and_leases_and_base_observation(
                &NewSession {
                    worktree_path: worktree_path_string.clone(),
                    branch: branch.clone(),
                    origin: SessionOrigin::Spawned,
                    task: Some(task.to_string()),
                    adoption_base: Some(base.clone()),
                    adopted_head: Some(base.clone()),
                    diff_base: Some(base.clone()),
                    repository_contract: Some(repository_contract),
                    pid: Some(pid as i64),
                    command: Some(command.to_string()),
                    log_path: Some(log_path_string.clone()),
                    agent_identity: agent_identity.map(str::to_string),
                },
                &context,
                &[],
                worktree_instance_witness.as_ref(),
                Some(&base_observation),
            );
        let session = match registration {
            Ok(session) => session,
            Err(registration_error) => {
                let primary = BrokerOpError::Store(registration_error);
                match self.store.session_for_worktree(&worktree_path_string) {
                    Ok(Some(session))
                        if start_agent_registration_matches(
                            &session,
                            &worktree_path_string,
                            &branch,
                            &base,
                            pid,
                            command,
                            &log_path_string,
                        ) =>
                    {
                        // Registration commits before its confirmation read.
                        // This exact row is sufficient to continue if that
                        // post-commit read was the failing step.
                        session
                    }
                    Ok(None) => {
                        if let Err(reason) = agent.abort() {
                            return Err(BrokerOpError::StartAgentRollback {
                                primary: Box::new(primary),
                                recovery: vec![format!(
                                    "gated agent pid {pid} did not stop/reap ({reason}); retained worktree {worktree_path_string} and log {log_path_string}"
                                )],
                            });
                        }
                        return Err(start_agent_setup_failure(
                            &self.repo,
                            &worktree_path,
                            &branch,
                            &base,
                            Some(&created_log),
                            primary,
                        ));
                    }
                    Ok(Some(_)) => {
                        let cleanup = agent
                            .abort()
                            .map(|()| "; gated child was stopped and reaped".to_string())
                            .unwrap_or_else(|reason| {
                                format!("; gated child stop/reap is incomplete: {reason}")
                            });
                        return Err(BrokerOpError::StartAgentRegistrationUncertain {
                            registration_error: primary.to_string(),
                            pid,
                            worktree_path: worktree_path_string,
                            log_path: log_path_string,
                            cleanup,
                        });
                    }
                    Err(probe_error) => {
                        let cleanup = agent
                            .abort()
                            .map(|()| "; gated child was stopped and reaped".to_string())
                            .unwrap_or_else(|reason| {
                                format!("; gated child stop/reap is incomplete: {reason}")
                            });
                        return Err(BrokerOpError::StartAgentRegistrationUncertain {
                            registration_error: format!(
                                "{primary}; exact-row probe failed: {probe_error}"
                            ),
                            pid,
                            worktree_path: worktree_path_string,
                            log_path: log_path_string,
                            cleanup,
                        });
                    }
                }
            }
        };
        // The row now protects the checkout; the narrow claim is done.
        reservation.release();
        record_workspace_create_event(
            &mut self.store,
            &self.main_root,
            &worktree,
            session.id,
            &base,
            phase_timings_ms
                .get("git_worktree_add")
                .copied()
                .unwrap_or_default(),
        );

        if let Err(source) = agent.release() {
            record_agent_execution_event(
                &mut self.store,
                &self.main_root,
                &worktree,
                AgentExecutionTelemetry {
                    session_id: session.id,
                    base_target_sha: &base,
                    pid,
                    outcome: crate::audit::BrokerOutcome::Error,
                    duration_ms: u64::try_from(agent_execution_started.elapsed().as_millis())
                        .unwrap_or(u64::MAX),
                },
            );
            drop(agent_execution_span);
            let cleanup = match agent.abort() {
                Ok(()) => match self.store.set_session_status(
                    session.id,
                    SessionStatus::Exited,
                    Some(125),
                ) {
                    Ok(()) => "; gated child was stopped/reaped and session marked exited".into(),
                    Err(error) => format!(
                        "; gated child was stopped/reaped, but marking the registered session exited failed: {error}"
                    ),
                },
                Err(reason) => format!("; gated child stop/reap is incomplete: {reason}"),
            };
            return Err(BrokerOpError::StartAgentRelease {
                session_id: session.id,
                pid,
                worktree_path: worktree_path_string.into_boxed_str(),
                log_path: log_path_string.into_boxed_str(),
                reason: source.to_string(),
                cleanup,
            });
        }

        record_agent_execution_event(
            &mut self.store,
            &self.main_root,
            &worktree,
            AgentExecutionTelemetry {
                session_id: session.id,
                base_target_sha: &base,
                pid,
                outcome: crate::audit::BrokerOutcome::Ok,
                duration_ms: u64::try_from(agent_execution_started.elapsed().as_millis())
                    .unwrap_or(u64::MAX),
            },
        );
        drop(agent_execution_span);

        phase_timings_ms.insert(
            "agent_setup".into(),
            u64::try_from(agent_setup_started.elapsed().as_millis()).unwrap_or(u64::MAX),
        );
        Ok(TimedStartReport {
            phase_timings_ms,
            report: StartAgentReport {
                session,
                start_base,
                worktree_placement,
            },
        })
    }
}

fn start_agent_registration_matches(
    session: &Session,
    worktree_path: &str,
    branch: &str,
    base: &str,
    pid: u32,
    command: &str,
    log_path: &str,
) -> bool {
    session.worktree_path == worktree_path
        && session.branch == branch
        && session.status == SessionStatus::Active
        && session.origin == SessionOrigin::Spawned
        && session.pid == Some(pid as i64)
        && session.command.as_deref() == Some(command)
        && session.log_path.as_deref() == Some(log_path)
        && session.adoption_base.as_deref() == Some(base)
        && session.adopted_head.as_deref() == Some(base)
        && session.diff_base.as_deref() == Some(base)
}

fn start_agent_setup_failure(
    repo: &GitRepo,
    worktree_path: &Path,
    branch: &str,
    base: &str,
    created_log: Option<&CreatedAgentLog>,
    primary: BrokerOpError,
) -> BrokerOpError {
    let recovery = rollback_unregistered_start(repo, worktree_path, branch, base, created_log);
    if recovery.is_empty() {
        primary
    } else {
        BrokerOpError::StartAgentRollback {
            primary: Box::new(primary),
            recovery,
        }
    }
}
