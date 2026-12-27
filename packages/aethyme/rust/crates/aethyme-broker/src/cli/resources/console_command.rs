//! `broker console`.

use super::*;

pub(in super::super) fn run_console(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .unwrap_or("status");
    let (config, repository, repo, main_root, worktree_root) = console_context()?;
    let revision = crate::console_revision(&repo)?;
    let identity = crate::console_identity(&config, &repository, &main_root, &worktree_root)
        .with_revision(&revision);
    match action {
        "status" | "list" => {
            let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
            let leases = crate::console_leases(&coordinator.list(false)?, &repository);
            let markers = crate::read_console_markers()?;
            let canonical_fingerprint = crate::worktree_fingerprint(&main_root);
            if parsed.json {
                let running: Vec<_> = leases
                    .iter()
                    .map(|lease| {
                        let marker = crate::console_marker_for_lease(&markers, lease);
                        let health = crate::console_health(lease, marker);
                        let marker_revision = marker.map(|record| {
                            serde_json::json!({
                                "branch": record.marker.branch,
                                "commit": record.marker.commit,
                                "dirty": record.marker.dirty,
                                "integration_branch": record.marker.integration_branch,
                                "integration_head": record.marker.integration_head,
                                "integration_relation": record.marker.integration_relation,
                                "ahead_commits": record.marker.ahead_commits,
                                "behind_commits": record.marker.behind_commits,
                            })
                        });
                        serde_json::json!({
                            "lease_id": lease.lease_id,
                            "port": crate::console_port(lease),
                            "worktree_fingerprint": lease.worktree_fingerprint,
                            "canonical": marker.map_or(
                                lease.worktree_fingerprint == canonical_fingerprint,
                                |record| record.marker.canonical,
                            ),
                            "parallel": marker.is_some_and(|record| record.marker.parallel),
                            "worktree": marker.map(|record| record.marker.worktree.clone()),
                            "branch": marker.map(|record| record.marker.branch.clone()),
                            "commit": marker.map(|record| record.marker.commit.clone()),
                            "dirty": marker.map(|record| record.marker.dirty),
                            "integration_branch": marker.map(|record| record.marker.integration_branch.clone()),
                            "integration_head": marker.and_then(|record| record.marker.integration_head.clone()),
                            "integration_relation": marker.map(|record| record.marker.integration_relation),
                            "ahead_commits": marker.map(|record| record.marker.ahead_commits),
                            "behind_commits": marker.map(|record| record.marker.behind_commits),
                            "revision": marker_revision,
                            "marker": marker.map(|record| serde_json::json!({
                                "path": record.path,
                                "digest": record.marker.marker_digest,
                            })),
                            "state": lease.state.as_str(),
                            "holder_pid": lease.holder_pid,
                            "holder_alive": health.holder_alive,
                            "checkout": health.checkout,
                            "stale": health.is_stale(),
                            "stale_reasons": health.stale_reasons,
                            "stop_command": health
                                .is_stale()
                                .then(|| console_stop_command(&lease.lease_id)),
                            "expires_at": lease.expires_at,
                        })
                    })
                    .collect();
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "identity": identity,
                        "canonical_checkout": main_root,
                        "this_checkout": worktree_root,
                        "stale_count": running
                            .iter()
                            .filter(|row| row["stale"] == serde_json::Value::Bool(true))
                            .count(),
                        "running": running,
                    }))?
                );
            } else {
                out!("Console mode: {}", config.mode.as_str());
                out!("Canonical checkout: {}", main_root.display());
                out!(
                    "This checkout: {} ({})",
                    worktree_root.display(),
                    if identity.canonical {
                        "canonical"
                    } else {
                        "agent worktree — not canonical"
                    }
                );
                out!(
                    "Current revision: {} @ {} ({}, integration: {}{}{})",
                    revision.branch,
                    short_sha(&revision.commit),
                    if revision.dirty { "dirty" } else { "clean" },
                    revision.integration_relation.as_str(),
                    revision
                        .integration_head
                        .as_deref()
                        .map(|head| format!(" @ {}", short_sha(head)))
                        .unwrap_or_default(),
                    if revision.integration_relation
                        == crate::ConsoleIntegrationRelation::Unavailable
                    {
                        " (ref unavailable)"
                    } else {
                        ""
                    }
                );
                if leases.is_empty() {
                    out!("Running consoles: none");
                } else {
                    out!("Running consoles: {}", leases.len());
                    for lease in &leases {
                        let marker = crate::console_marker_for_lease(&markers, lease);
                        let health = crate::console_health(lease, marker);
                        let revision_label = marker.map_or_else(
                            || "marker missing".to_string(),
                            |record| {
                                format!(
                                    "{} @ {}{}",
                                    record.marker.branch,
                                    short_sha(&record.marker.commit),
                                    if record.marker.dirty { " (dirty)" } else { "" }
                                )
                            },
                        );
                        out!(
                            "  {:<10} lease {} port {:<6} pid {:<8} {}{} — {}{} [checkout {}]",
                            lease.state.as_str(),
                            &lease.lease_id[..12.min(lease.lease_id.len())],
                            crate::console_port(lease).unwrap_or("-"),
                            lease
                                .holder_pid
                                .map_or_else(|| "-".into(), |pid| pid.to_string()),
                            &lease.worktree_fingerprint[..12.min(lease.worktree_fingerprint.len())],
                            if lease.worktree_fingerprint == canonical_fingerprint {
                                " (canonical)"
                            } else {
                                " (worktree)"
                            },
                            revision_label,
                            if marker.is_some_and(|record| record.marker.parallel) {
                                " [parallel]"
                            } else {
                                ""
                            },
                            health.checkout.as_str(),
                        );
                        if health.is_stale() {
                            out!(
                                "    stale: {}; stop with: {}",
                                health
                                    .stale_reasons
                                    .iter()
                                    .map(|reason| reason.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", "),
                                console_stop_command(&lease.lease_id),
                            );
                        }
                    }
                }
            }
        }
        "plan" => {
            let Some(request) = crate::console_request_with_options(
                &config,
                &repository,
                &worktree_root,
                "plan",
                None,
                parsed.allow_parallel,
            ) else {
                return unmanaged_notice(parsed.json, "plan");
            };
            let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
            let plan = coordinator.plan(&request)?;
            if parsed.json {
                let mut value = serde_json::to_value(&plan)?;
                value["allow_parallel"] = serde_json::Value::Bool(parsed.allow_parallel);
                out!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                out!(
                    "Console plan ({}) — {} (advisory; run is authoritative)",
                    config.mode.as_str(),
                    if plan.available {
                        "available"
                    } else {
                        "blocked"
                    }
                );
                for allocation in &plan.proposed {
                    out!(
                        "  proposed {:<12} {:<14} {}",
                        allocation.key,
                        allocation.kind,
                        allocation.value
                    );
                }
                for conflict in &plan.conflicts {
                    out!(
                        "  conflict {:<12} {}",
                        conflict.resource_key,
                        conflict.reason
                    );
                }
            }
        }
        "run" => {
            if parsed.exec_command.is_empty() {
                return Err(UsageError::Message(
                    "console run requires -- <command> [args...]".into(),
                ));
            }
            let run_id = format!(
                "pid{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
            );
            let Some(request) = crate::console_request_with_options(
                &config,
                &repository,
                &worktree_root,
                &run_id,
                Some(std::process::id()),
                parsed.allow_parallel,
            ) else {
                // Unmanaged reserves nothing, so there is nothing to supervise.
                // Running the command anyway keeps one spelling of "start the
                // console" working in every mode.
                return run_unmanaged_console(&parsed.exec_command, &worktree_root, parsed.json);
            };
            let wait = parsed
                .wait
                .as_deref()
                .map(parse_resource_duration)
                .transpose()?
                .unwrap_or_default();
            let mut coordinator = crate::HostResourceCoordinator::open_default()?;
            let json = parsed.json;
            let mut marker_path = None;
            let marker_repository = repository.clone();
            let marker_worktree = worktree_root.clone();
            let mut phase_timings_ms = std::collections::BTreeMap::new();
            let report = coordinator.run_supervised_with_environment_observed(
                &request,
                wait,
                &parsed.exec_command,
                parsed.cleanup_command.as_deref(),
                &worktree_root,
                |grant| {
                    let marker = crate::ConsoleRuntimeMarker::for_grant(
                        grant,
                        &marker_repository,
                        &marker_worktree,
                        config.mode,
                        identity.canonical,
                        parsed.allow_parallel,
                        &crate::console_revision(&repo).map_err(|error| {
                            std::io::Error::other(format!(
                                "cannot identify console revision: {error}"
                            ))
                        })?,
                    )?;
                    let path = crate::write_console_marker(&marker)?;
                    marker_path = Some(path.clone());
                    if json {
                        eprintln!(
                            "{}",
                            serde_json::json!({
                                "type": "console_marker",
                                "marker": {
                                    "path": path,
                                    "digest": marker.marker_digest,
                                    "repository": marker.repository,
                                    "branch": marker.branch,
                                    "commit": marker.commit,
                                    "dirty": marker.dirty,
                                    "worktree": marker.worktree,
                                    "port": marker.port,
                                    "canonical": marker.canonical,
                                    "parallel": marker.parallel,
                                    "integration_branch": marker.integration_branch,
                                    "integration_head": marker.integration_head,
                                    "integration_relation": marker.integration_relation,
                                    "ahead_commits": marker.ahead_commits,
                                    "behind_commits": marker.behind_commits,
                                },
                            })
                        );
                    } else {
                        eprintln!(
                            "console: source={} branch={} commit={} dirty={} canonical={} integration={} port={} marker={}",
                            marker.worktree,
                            marker.branch,
                            marker.commit,
                            if marker.dirty { "yes" } else { "no" },
                            if marker.canonical { "yes" } else { "no" },
                            marker.integration_relation.as_str(),
                            marker.port,
                            path.display()
                        );
                    }
                    Ok(std::collections::BTreeMap::from([
                        (
                            crate::CONSOLE_MARKER_ENV.to_string(),
                            path.display().to_string(),
                        ),
                        (
                            crate::CONSOLE_MARKER_DIGEST_ENV.to_string(),
                            marker.marker_digest.clone(),
                        ),
                    ]))
                },
                |message| {
                    if json {
                        eprintln!(
                            "{}",
                            serde_json::json!({
                                "type": "console_run_event",
                                "request_id": request.request_id,
                                "message": message,
                            })
                        );
                    } else {
                        eprintln!("console: {message}");
                    }
                },
                |phase, duration_ms| {
                    record_resource_run_phase(&mut phase_timings_ms, phase, duration_ms)
                },
            );
            let report = match report {
                Ok(report) => report,
                // Contention here is the feature, not a fault: in `singular`
                // it means a console is already serving this repository. Say
                // which one instead of reporting a bare resource conflict.
                Err(crate::HostResourceRunError::Resource(
                    crate::HostResourceError::Conflict { conflicts, .. },
                )) => {
                    let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
                    let running = crate::console_leases(&coordinator.list(false)?, &repository);
                    let mut message =
                        String::from("a console is already running for this repository");
                    for lease in &running {
                        message.push_str(&format!(
                            "\n  port {} pid {} (aethyme broker advanced console status)",
                            crate::console_port(lease).unwrap_or("-"),
                            lease
                                .holder_pid
                                .map_or_else(|| "-".into(), |pid| pid.to_string()),
                        ));
                    }
                    if running.is_empty() {
                        for conflict in &conflicts {
                            message.push_str(&format!(
                                "\n  {} {}",
                                conflict.resource_key, conflict.reason
                            ));
                        }
                    }
                    if let Some(path) = marker_path.as_deref() {
                        crate::remove_console_marker(path)?;
                    }
                    return Err(UsageError::Message(message));
                }
                Err(error) => {
                    if let Some(path) = marker_path.as_deref() {
                        crate::remove_console_marker(path)?;
                    }
                    return Err(error.into());
                }
            };
            if let Some(path) = marker_path.as_deref() {
                crate::remove_console_marker(path).map_err(|error| {
                    UsageError::Message(format!(
                        "console stopped but could not remove runtime marker {}: {error}",
                        path.display()
                    ))
                })?;
            }
            if json {
                eprintln!(
                    "{}",
                    serialize_timed_resource_run_report(&report, &phase_timings_ms)?
                );
            } else {
                eprintln!(
                    "console: child={} final={} phases_ms=[{}]",
                    report.child_exit_code,
                    report.final_lease_state.as_str(),
                    format_phase_timings_ms(&phase_timings_ms)
                );
            }
            let exit = if report.child_exit_code != 0 {
                report.child_exit_code
            } else if report.authority_lost
                || report.final_lease_state != crate::HostLeaseState::Released
            {
                70
            } else {
                0
            };
            if exit != 0 {
                note_supervised_failure(&report);
                return Err(UsageError::SilentExit(exit));
            }
        }
        "stop" => stop_console(&parsed, &repository)?,
        other => {
            return Err(UsageError::Message(format!(
                "unknown console action {other:?}; expected status, list, plan, run, or stop"
            )));
        }
    }
    Ok(())
}
