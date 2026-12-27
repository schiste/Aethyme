//! The supervised run of a command under a lease.

use super::*;

impl HostResourceCoordinator {
    /// CLI-facing execution path that reports completed wall-clock phases
    /// without changing the public `HostResourceRunReport` Rust API.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_supervised_with_environment_observed<F, P, O>(
        &mut self,
        request: &HostResourceRequest,
        wait: std::time::Duration,
        command: &[String],
        cleanup_command: Option<&str>,
        cwd: &Path,
        mut prepare_environment: P,
        mut event: F,
        mut observe_phase: O,
    ) -> Result<HostResourceRunReport, HostResourceRunError>
    where
        F: FnMut(&str),
        P: FnMut(&HostResourceGrant) -> Result<BTreeMap<String, String>, std::io::Error>,
        O: FnMut(&'static str, u128),
    {
        if command.is_empty() {
            return Err(HostResourceRunError::Resource(
                HostResourceError::InvalidRequest("supervised command must not be empty".into()),
            ));
        }
        // `resource_acquisition`, `child_execution` and `cleanup_execution`
        // are also spans, so the command's attribution counts them as queue
        // and child time.
        let acquire_started = std::time::Instant::now();
        let acquisition = crate::phase_telemetry::span("resource_acquisition");
        let mut last_wait_notice = None;
        let mut last_position = None;
        let grant_result = self.acquire_with_wait_inner(request, wait, true, |message, queue| {
            let emit = last_position != Some(queue.position)
                || last_wait_notice.is_none_or(|last: std::time::Instant| {
                    last.elapsed() >= std::time::Duration::from_secs(10)
                });
            if emit {
                event(&format!("waiting: {message}; {}", describe_queue(queue)));
                last_wait_notice = Some(std::time::Instant::now());
                last_position = Some(queue.position);
            }
        });
        drop(acquisition);
        let waited_ms = acquire_started.elapsed().as_millis();
        observe_phase("resource_acquisition", waited_ms);
        let mut grant = grant_result?;
        event(&format!(
            "granted lease {} generation {} after {}ms",
            grant.lease.lease_id, grant.lease.generation, waited_ms
        ));

        let environment_started = std::time::Instant::now();
        let environment_result = prepare_environment(&grant);
        observe_phase(
            "environment_preparation",
            environment_started.elapsed().as_millis(),
        );
        let environment = match environment_result {
            Ok(environment) => environment,
            Err(source) => {
                crate::warn_unrecorded(
                    "quarantine the host resource lease",
                    quarantine_run_lease_observed(self, &grant, &mut observe_phase),
                );
                return Err(HostResourceRunError::Environment(source));
            }
        };

        let child_spawn_started = std::time::Instant::now();
        let child_result =
            spawn_resource_process(command, cwd, &grant, &environment).map_err(|source| {
                HostResourceRunError::Spawn {
                    program: command[0].clone(),
                    source,
                }
            });
        observe_phase("child_spawn", child_spawn_started.elapsed().as_millis());
        let mut child = match child_result {
            Ok(child) => child,
            Err(error) => {
                crate::warn_unrecorded(
                    "quarantine the host resource lease",
                    quarantine_run_lease_observed(self, &grant, &mut observe_phase),
                );
                return Err(error);
            }
        };
        let child_execution_started = std::time::Instant::now();
        let execution = crate::phase_telemetry::span("child_execution");
        let child_completion_result = supervise_process(
            self,
            &mut grant,
            request.ttl_seconds,
            &mut child,
            &mut event,
            &mut observe_phase,
        );
        drop(execution);
        observe_phase(
            "child_execution",
            child_execution_started.elapsed().as_millis(),
        );
        let child_completion = child_completion_result?;
        let child_signal = exit_signal(&child_completion.status);
        let child_exit_code = portable_exit_code(&child_completion.status);

        let mut cleanup_exit_code = None;
        let child_group_absent = child_completion.process_group == ProcessGroupObservation::Absent;
        let mut lifecycle_safe = child_group_absent;
        if !child_group_absent {
            event(&format!(
                "original supervised process group {} after leader exit; resource lease will be quarantined",
                child_completion.process_group.description()
            ));
        }
        if let Some(cleanup) = cleanup_command {
            if child_group_absent {
                let cleanup_started = std::time::Instant::now();
                let execution = crate::phase_telemetry::span("cleanup_execution");
                event("running exact cleanup command");
                let cleanup_argv = vec!["sh".to_string(), "-c".to_string(), cleanup.to_string()];
                let cleanup_child =
                    spawn_resource_process(&cleanup_argv, cwd, &grant, &environment).map_err(
                        |source| HostResourceRunError::Spawn {
                            program: "sh".into(),
                            source,
                        },
                    );
                let mut cleanup_child = match cleanup_child {
                    Ok(child) => child,
                    Err(error) => {
                        observe_phase("cleanup_execution", cleanup_started.elapsed().as_millis());
                        crate::warn_unrecorded(
                            "quarantine the host resource lease",
                            quarantine_run_lease_observed(self, &grant, &mut observe_phase),
                        );
                        return Err(error);
                    }
                };
                let cleanup_completion_result = supervise_process(
                    self,
                    &mut grant,
                    request.ttl_seconds,
                    &mut cleanup_child,
                    &mut event,
                    &mut observe_phase,
                );
                drop(execution);
                observe_phase("cleanup_execution", cleanup_started.elapsed().as_millis());
                let cleanup_completion = cleanup_completion_result?;
                cleanup_exit_code = Some(portable_exit_code(&cleanup_completion.status));
                let cleanup_group_absent =
                    cleanup_completion.process_group == ProcessGroupObservation::Absent;
                lifecycle_safe = cleanup_completion.status.success() && cleanup_group_absent;
                if !cleanup_group_absent {
                    event(&format!(
                        "cleanup process group {} after leader exit; resource lease will be quarantined",
                        cleanup_completion.process_group.description()
                    ));
                }
            } else {
                event(
                    "skipping exact cleanup command because the original process group may still contain writers",
                );
            }
        }

        let authority_lost = grant.lease.state != HostLeaseState::Active;
        let finalization_started = std::time::Instant::now();
        let final_lease_result = if lifecycle_safe && !authority_lost {
            self.release_supervised_verified(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
        } else {
            self.quarantine(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
        };
        observe_phase(
            "lease_finalization",
            finalization_started.elapsed().as_millis(),
        );
        let final_lease = final_lease_result?;
        event(match final_lease.state {
            HostLeaseState::Released => "released resource bundle",
            HostLeaseState::Quarantined => "quarantined resource bundle; reconciliation required",
            HostLeaseState::Active => "resource bundle remains active",
        });
        Ok(HostResourceRunReport {
            schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: request.request_id.clone(),
            lease_id: final_lease.lease_id,
            generation: final_lease.generation,
            waited_ms,
            child_exit_code,
            child_signal,
            cleanup_exit_code,
            authority_lost,
            final_lease_state: final_lease.state,
        })
    }
}
