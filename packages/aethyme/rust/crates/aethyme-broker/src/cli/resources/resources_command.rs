//! `broker resources`.

use super::*;

pub(in super::super) fn run_resources(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message(
            "resources requires plan, explain, pressure, acquire, run, artifact-run, renew, release, list, or reconcile"
                .into(),
        )
        })?;
    match action {
        "pressure" => {
            if parsed.positional.len() != 1 {
                return Err(UsageError::Message(
                    "resources pressure takes no positional arguments".into(),
                ));
            }
            let reclaim = match (parsed.reclaim_mcp, parsed.idle_hours) {
                (true, Some(idle_hours)) => Some(crate::mcp_processes::ReclaimOptions {
                    idle_hours,
                    apply: parsed.apply,
                }),
                (true, None) => {
                    return Err(UsageError::Message(
                        "resources pressure --reclaim-mcp requires --idle-hours <n>".into(),
                    ));
                }
                (false, idle) if idle.is_some() || parsed.apply => {
                    return Err(UsageError::Message(
                        "--idle-hours and --apply apply only with --reclaim-mcp".into(),
                    ));
                }
                (false, _) => None,
            };
            let report = open_broker(true)?.resource_pressure_report_with(reclaim)?;
            // Both modes retain explicit null/omission semantics and scope.
            out!("{}", serde_json::to_string_pretty(&report)?);
        }
        "plan" | "explain" | "acquire" => {
            let path = parsed.positional.get(1).map(PathBuf::from).ok_or_else(|| {
                UsageError::Message(format!("resources {action} requires <request.json>"))
            })?;
            let request: crate::HostResourceRequest = read_resource_json(&path)?;
            if action == "plan" {
                let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
                let plan = coordinator.plan(&request)?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&plan)?);
                } else {
                    out!(
                        "Request {} — {} (advisory; acquire is authoritative)",
                        plan.request_id,
                        if plan.available {
                            "available"
                        } else {
                            "blocked"
                        }
                    );
                    for allocation in &plan.proposed {
                        out!(
                            "  proposed {:<20} {:<14} {}",
                            allocation.key,
                            allocation.kind,
                            allocation.value
                        );
                    }
                    for conflict in &plan.conflicts {
                        out!(
                            "  conflict {:<20} {}",
                            conflict.resource_key,
                            conflict.reason
                        );
                    }
                }
            } else if action == "explain" {
                let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
                let explanation = coordinator.explain(&request)?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&explanation)?);
                } else {
                    render_host_resource_explanation(&explanation);
                }
            } else {
                let mut coordinator = crate::HostResourceCoordinator::open_default()?;
                let wait = parsed
                    .wait
                    .as_deref()
                    .map(parse_resource_duration)
                    .transpose()?
                    .unwrap_or_default();
                let started = std::time::Instant::now();
                // A zero wait makes one non-waiting attempt, which is queued
                // behind every live waiter like any other non-waiting request.
                let acquired = coordinator.acquire_with_wait(&request, wait, |_| {});
                let wait_stats = coordinator.last_wait_stats();
                record_resource_wait_metric(wait_stats, None);
                let grant = match acquired {
                    Ok(grant) => grant,
                    Err(crate::HostResourceError::Conflict {
                        code, conflicts, ..
                    }) if parsed.json => {
                        emit_contention_advice(&code);
                        out!(
                            "{}",
                            serde_json::to_string_pretty(&ResourceAcquireFailure {
                                retryable: code == "resource_contention",
                                code: &code,
                                request_id: &request.request_id,
                                waited_ms: started.elapsed().as_millis(),
                                conflicts: &conflicts,
                                queue: wait_stats.and_then(|stats| stats.final_queue.as_ref()),
                            })?
                        );
                        return Err(UsageError::SilentExit(75));
                    }
                    Err(error) => {
                        if let crate::HostResourceError::Conflict { code, .. } = &error {
                            emit_contention_advice(code);
                        }
                        return Err(error.into());
                    }
                };
                if let Some(path) = parsed.grant_out.as_deref() {
                    write_private_grant(path, &grant)?;
                }
                if parsed.json && parsed.grant_out.is_some() {
                    out!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "lease": grant.lease,
                            "grant_path": parsed.grant_out,
                        }))?
                    );
                } else if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&grant)?);
                } else {
                    render_host_lease(&grant.lease);
                    if let Some(path) = parsed.grant_out {
                        out!("Private grant: {}", path.display());
                    } else {
                        out!("Ownership token: {}", grant.ownership_token);
                        out!("Store the complete JSON grant privately for renew/release.");
                    }
                }
            }
        }
        "renew" | "release" => {
            let mut coordinator = crate::HostResourceCoordinator::open_default()?;
            let argument = parsed.positional.get(1).ok_or_else(|| {
                UsageError::Message(format!("resources {action} requires <grant.json>"))
            })?;
            let path = PathBuf::from(argument);
            // A lease id here is a natural mistake, and reporting it as a missing
            // file sends the operator looking for the wrong thing (issue #139).
            if !path.exists()
                && let Some(lease) = coordinator
                    .list(false)?
                    .into_iter()
                    .find(|lease| &lease.lease_id == argument)
            {
                return Err(UsageError::Message(format!(
                    "resources {action} takes the grant JSON written at acquire, not a lease \
                         id; {argument} is a {} lease. The grant carries the ownership token that \
                         authorizes {action}, and a holder that died leaves none to reuse -- \
                         reclaim that lease instead: aethyme broker advanced resources reconcile \
                         {argument} --confirm {}",
                    lease.state.as_str(),
                    lease.generation,
                )));
            }
            let mut grant: crate::HostResourceGrant = read_resource_json(&path)?;
            if action == "release" {
                refuse_environment_owned(&grant.lease.lease_id, "release")?;
            }
            grant.lease = if action == "renew" {
                let ttl = parsed.ttl_seconds.ok_or_else(|| {
                    UsageError::Message("resources renew requires --ttl <seconds>".into())
                })?;
                let ttl = u64::try_from(ttl)
                    .map_err(|_| UsageError::Message("--ttl must be positive".into()))?;
                coordinator.renew(
                    &grant.lease.lease_id,
                    grant.lease.generation,
                    &grant.ownership_token,
                    ttl,
                )?
            } else {
                coordinator.release(
                    &grant.lease.lease_id,
                    grant.lease.generation,
                    &grant.ownership_token,
                )?
            };
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&grant)?);
            } else {
                render_host_lease(&grant.lease);
            }
        }
        "run" | "artifact-run" => {
            let argument = parsed.positional.get(1).ok_or_else(|| {
                UsageError::Message(if action == "artifact-run" {
                    "resources artifact-run requires <path>".into()
                } else {
                    "resources run requires <request.json>".into()
                })
            })?;
            if parsed.exec_command.is_empty() {
                return Err(UsageError::Message(format!(
                    "resources {action} requires -- <command> [args...]"
                )));
            }
            let request: crate::HostResourceRequest = if action == "artifact-run" {
                if parsed.positional.len() != 2 {
                    return Err(UsageError::Message(
                        "artifact-run requires exactly one repository-relative artifact path"
                            .into(),
                    ));
                }
                let session = parsed.session.ok_or_else(|| {
                    UsageError::Message("artifact-run requires --session <id>".into())
                })?;
                let cwd = std::env::current_dir()
                    .map_err(|error| UsageError::Message(error.to_string()))?;
                crate::artifact_claim::request(&open_broker(true)?, &cwd, session, argument)
                    .map_err(|error| UsageError::Message(error.to_string()))?
            } else {
                read_resource_json(Path::new(argument))?
            };
            let wait = parsed
                .wait
                .as_deref()
                .map(parse_resource_duration)
                .transpose()?
                .unwrap_or_default();
            let cwd =
                std::env::current_dir().map_err(|error| UsageError::Message(error.to_string()))?;
            let mut coordinator = crate::HostResourceCoordinator::open_default()?;
            let json = parsed.json;
            let mut phase_timings_ms = std::collections::BTreeMap::new();
            let report = coordinator.run_supervised_with_environment_observed(
                &request,
                wait,
                &parsed.exec_command,
                parsed.cleanup_command.as_deref(),
                &cwd,
                |_grant| Ok(std::collections::BTreeMap::new()),
                |message| {
                    write_resource_run_event(
                        std::io::stderr().lock(),
                        json,
                        &request.request_id,
                        message,
                    );
                },
                |phase, duration_ms| {
                    record_resource_run_phase(&mut phase_timings_ms, phase, duration_ms)
                },
            );
            let wait_stats = coordinator.last_wait_stats();
            record_resource_wait_metric(wait_stats, Some(&phase_timings_ms));
            let report = match report {
                Ok(report) => report,
                Err(crate::HostResourceRunError::Resource(
                    crate::HostResourceError::Conflict {
                        code, conflicts, ..
                    },
                )) if json => {
                    emit_contention_advice(&code);
                    eprintln!(
                        "{}",
                        serde_json::to_string(&ResourceAcquireFailure {
                            retryable: code == "resource_contention",
                            code: &code,
                            request_id: &request.request_id,
                            waited_ms: wait_stats
                                .map_or(wait.as_millis(), |stats| { u128::from(stats.waited_ms) }),
                            conflicts: &conflicts,
                            queue: wait_stats.and_then(|stats| stats.final_queue.as_ref()),
                        })?
                    );
                    return Err(UsageError::SilentExit(75));
                }
                Err(error) => {
                    if let crate::HostResourceRunError::Resource(
                        crate::HostResourceError::Conflict { code, .. },
                    ) = &error
                    {
                        emit_contention_advice(code);
                    }
                    return Err(error.into());
                }
            };
            if json {
                eprintln!(
                    "{}",
                    serialize_timed_resource_run_report(&report, &phase_timings_ms)?
                );
            } else {
                eprintln!(
                    "resource run: child={} cleanup={} final={} phases_ms=[{}]",
                    report.child_exit_code,
                    report
                        .cleanup_exit_code
                        .map_or_else(|| "not-requested".into(), |code| code.to_string()),
                    report.final_lease_state.as_str(),
                    format_phase_timings_ms(&phase_timings_ms)
                );
            }
            let lifecycle_failed = report.authority_lost
                || report.cleanup_exit_code.is_some_and(|code| code != 0)
                || report.final_lease_state != crate::HostLeaseState::Released;
            let exit = if report.child_exit_code != 0 {
                report.child_exit_code
            } else if lifecycle_failed {
                70
            } else {
                0
            };
            if exit != 0 {
                note_supervised_failure(&report);
                return Err(UsageError::SilentExit(exit));
            }
        }
        "list" => {
            let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
            let leases = coordinator.list(parsed.all)?;
            if parsed.json {
                // The documented JSON shape is a lease array; the queue is
                // reported per request by `explain --json`.
                out!("{}", serde_json::to_string_pretty(&leases)?);
            } else {
                if leases.is_empty() {
                    out!("No active or quarantined host resource leases.");
                } else {
                    for lease in &leases {
                        render_host_lease(lease);
                    }
                }
                let waiting = coordinator.waiting()?;
                if !waiting.is_empty() {
                    out!("Waiting requests (arrival order):");
                    for waiter in &waiting {
                        let demands = waiter
                            .demands
                            .iter()
                            .map(|demand| {
                                let reserved = if demand.reserved { " (reserved)" } else { "" };
                                match demand.units {
                                    Some(units) => format!(
                                        "{} {}:{}/{}{reserved}",
                                        demand.kind,
                                        demand.resource,
                                        units,
                                        demand.limit.unwrap_or(0)
                                    ),
                                    None => {
                                        format!("{} {}{reserved}", demand.kind, demand.resource)
                                    }
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        out!(
                            "  {} position {} — waited {}ms, skipped {} time(s), pid {}: {}",
                            waiter.request_id,
                            waiter.position,
                            waiter.waited_ms,
                            waiter.times_skipped,
                            waiter
                                .waiter_pid
                                .map_or_else(|| "-".into(), |pid| pid.to_string()),
                            demands
                        );
                    }
                }
            }
        }
        "reap" if parsed.dry_run => {
            let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
            let preview = coordinator.preview_dead_holders()?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&preview)?);
            } else {
                out!(
                    "Dry run: {} dead-holder lease(s); {} capacity unit(s) could be reclaimed. No changes made.",
                    preview.candidates.len(),
                    preview.would_reclaim_capacity_units,
                );
                for lease in &preview.candidates {
                    out!(
                        "  lease {} generation {} pid {} — {} capacity unit(s), projected {}",
                        lease.lease_id,
                        lease.generation,
                        lease.holder_pid,
                        lease.capacity_units,
                        lease.state.as_str(),
                    );
                }
                for lease in &preview.not_reaped {
                    out!(
                        "  lease {} retained — {}",
                        lease.lease_id,
                        lease.reason.as_str()
                    );
                }
                out!(
                    "Named resources remain quarantined. This preview stops no processes or containers."
                );
            }
        }
        "reap" => {
            let mut coordinator = crate::HostResourceCoordinator::open_default()?;
            let report = coordinator.reap_dead_holders_with_diagnostics()?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Reaped {} dead holder(s): {} capacity unit(s) reclaimed, {} lease(s) released, {} lease(s) retained for cleanup.",
                    report.report.dead_holders_seen,
                    report.report.reclaimed_capacity_units,
                    report.report.released_leases,
                    report.report.retained_quarantined_leases,
                );
                for lease in &report.report.leases {
                    out!(
                        "  lease {} generation {} pid {} — reclaimed {} capacity unit(s), {}",
                        lease.lease_id,
                        lease.generation,
                        lease.holder_pid,
                        lease.capacity_units,
                        lease.state.as_str(),
                    );
                }
                for lease in &report.not_reaped {
                    out!(
                        "  lease {} not reaped — {}",
                        lease.lease_id,
                        lease.reason.as_str(),
                    );
                }
            }
        }
        "reconcile" => {
            let mut coordinator = crate::HostResourceCoordinator::open_default()?;
            let lease_id = parsed
                .positional
                .get(1)
                .ok_or_else(|| UsageError::Message(RESOURCES_RECONCILE_USAGE.into()))?;
            let generation = parsed
                .confirm
                .as_deref()
                .ok_or_else(|| UsageError::Message(RESOURCES_RECONCILE_USAGE.into()))?
                .parse::<u64>()
                .map_err(|_| {
                    UsageError::Message(format!(
                        "--confirm must be the full numeric generation; {RESOURCES_RECONCILE_USAGE}"
                    ))
                })?;
            refuse_environment_owned(lease_id, "reconcile")?;
            let lease = coordinator.reconcile(lease_id, generation)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&lease)?);
            } else {
                render_host_lease(&lease);
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown resources action {other:?}; expected plan, explain, pressure, acquire, run, artifact-run, renew, release, list, reap, or reconcile"
            )));
        }
    }
    Ok(())
}
