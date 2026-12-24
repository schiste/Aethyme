//! `broker leases`.

use super::*;

/// `broker leases`.
pub(in super::super) fn run_leases(parsed: Parsed) -> Result<(), UsageError> {
    validate_leases_arguments(&parsed)?;
    let export = parsed.positional.first().map(String::as_str) == Some("export");
    let mut broker = open_broker(parsed.read_only_snapshot || export)?;
    match parsed.positional.first().map(String::as_str) {
        None => {
            let mut overlaps = if parsed.read_only_snapshot {
                broker.lease_overlaps_snapshot()?
            } else {
                broker.refresh_leases()?
            };
            let mut leases = broker.store().active_leases()?;
            if let Some(session) = parsed.session {
                // Keep every overlap involving this session, including its
                // counterpart, while omitting unrelated repository-wide rows.
                broker.store().session(session)?;
                leases.retain(|lease| lease.session_id == session);
                overlaps
                    .retain(|overlap| overlap.session_a == session || overlap.session_b == session);
            }
            let overlap_pairs = broker.overlap_pairs_snapshot(&overlaps);
            if parsed.json {
                let mut result = serde_json::json!({
                    "leases": leases,
                    "overlaps": overlaps,
                    "overlap_pairs": overlap_pairs,
                });
                if let Some(session) = parsed.session {
                    result["session_filter"] = serde_json::json!(session);
                }
                out!("{}", serde_json::to_string_pretty(&result)?);
            } else if leases.is_empty() {
                out!("No active leases.");
            } else {
                out!("{:<4} {:<9} {:<21} PATH", "SID", "KIND", "SCOPE");
                for lease in leases {
                    out!(
                        "{:<4} {:<9} {:<21} {}",
                        lease.session_id,
                        lease.kind.as_str(),
                        match lease.scope() {
                            crate::types::LeaseScope::Exact => "exact",
                            crate::types::LeaseScope::RecursiveDirectory => "recursive directory",
                        },
                        lease.path
                    );
                }
                print_overlap_warnings(&overlap_pairs);
            }
        }
        Some("claim") => {
            let path = parsed
                .positional
                .get(1)
                .ok_or(UsageError::Message("claim requires a path".into()))?;
            let session = parsed
                .session
                .ok_or(UsageError::Message("claim requires --session <id>".into()))?;
            let session_info = broker.store().session(session)?;
            let paths = &parsed.positional[1..];
            if paths.len() > 1 {
                // Claims are independent: report every result and return a failure
                // if any path could not be claimed. Never imply atomicity.
                let mut results = Vec::with_capacity(paths.len());
                let mut failures = 0usize;
                let mut failure_reasons = Vec::new();
                for path in paths {
                    let is_directory = std::path::Path::new(&session_info.worktree_path)
                        .join(path)
                        .is_dir();
                    let scope_warning =
                        crate::leases::exact_directory_claim_warning(path, is_directory);
                    match broker.claim_lease(session, path, parsed.ttl_seconds.map(|s| s * 1000)) {
                        Ok(report) => results.push(serde_json::json!({
                            "requested_path": path,
                            "report": report,
                            "scope_warning": scope_warning,
                        })),
                        Err(error) => {
                            failures += 1;
                            failure_reasons.push(format!("{path}: {error}"));
                            results.push(serde_json::json!({
                                "requested_path": path,
                                "error": error.to_string(),
                            }));
                        }
                    }
                }
                let claimed = results
                    .iter()
                    .filter_map(|claim| Some(claim["report"]["path"].as_str()?.to_owned()))
                    .collect::<Vec<_>>();
                let mut result = serde_json::json!({
                    "session_id": session,
                    "atomic": false,
                    "failures": failures,
                    "claims": results,
                });
                if let Some(text) =
                    crate::agent_hook::knowledge::touch::claim(&broker, session, &claimed)
                {
                    result["knowledge_context"] =
                        serde_json::json!({"untrusted": true, "text": text});
                }
                out!("{}", serde_json::to_string_pretty(&result)?);
                if failures > 0 {
                    return Err(UsageError::Message(format!(
                        "{failures} lease claim(s) failed: {}",
                        failure_reasons.join("; ")
                    )));
                }
                return Ok(());
            }
            let is_directory = std::path::Path::new(&session_info.worktree_path)
                .join(path)
                .is_dir();
            let scope_warning = crate::leases::exact_directory_claim_warning(path, is_directory);
            let report = broker.claim_lease(session, path, parsed.ttl_seconds.map(|s| s * 1000))?;
            let knowledge = crate::agent_hook::knowledge::touch::claim(
                &broker,
                session,
                std::slice::from_ref(&report.path),
            );
            if parsed.json {
                let mut value = serde_json::to_value(&report)?;
                let object = value
                    .as_object_mut()
                    .expect("lease claim report is an object");
                object.insert(
                    "scope".into(),
                    serde_json::to_value(if report.path.ends_with('/') {
                        crate::types::LeaseScope::RecursiveDirectory
                    } else {
                        crate::types::LeaseScope::Exact
                    })?,
                );
                if let Some(warning) = scope_warning {
                    object.insert("warning".into(), serde_json::Value::String(warning));
                }
                if let Some(text) = knowledge {
                    object.insert(
                        "knowledge_context".into(),
                        serde_json::json!({"untrusted": true, "text": text}),
                    );
                }
                out!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                out!(
                    "Session {session} claimed {path} as a {} lease.",
                    if report.path.ends_with('/') {
                        "recursive directory"
                    } else {
                        "exact"
                    }
                );
                if let Some(warning) = scope_warning {
                    out!("  warning: {warning}");
                }
                for warning in &report.warnings {
                    out!(
                        "  note: {}",
                        crate::lease_wording::path_overlap(
                            &format!(
                                "session {} ({}) [{}]",
                                warning.session_id,
                                warning
                                    .holder_context
                                    .as_deref()
                                    .or(warning.holder_status.as_deref())
                                    .unwrap_or("unknown"),
                                warning.kind.as_str()
                            ),
                            &warning.path,
                            warning.reason.as_deref()
                        )
                    );
                    if let Some(changes) = &warning.other_changes {
                        out!("{}", crate::overlap_diff::render(changes, "    "));
                    }
                }
                if let Some(text) = knowledge {
                    out!("{text}");
                }
            }
        }
        Some("plan") => {
            let paths = parsed.positional.get(1..).unwrap_or_default();
            if paths.is_empty() {
                return Err(UsageError::Message(
                    "plan requires at least one path".into(),
                ));
            }
            let mut report = broker.plan_leases(paths, parsed.session)?;
            broker.attach_plan_changes(&mut report);
            let coverage = if let Some(session_id) = parsed.session {
                let leases = broker.store().active_leases()?;
                let normalized_paths = report
                    .paths
                    .iter()
                    .map(|path| path.path.clone())
                    .collect::<Vec<_>>();
                Some(crate::leases::plan_lease_coverage(
                    session_id,
                    &normalized_paths,
                    &leases,
                    &crate::leases::LeaseIgnoreRules::load(broker.main_root()),
                ))
            } else {
                None
            };
            if parsed.json {
                let mut value = serde_json::to_value(&report)?;
                value
                    .as_object_mut()
                    .expect("lease plan is an object")
                    .insert(
                        "shared_edit_owners".into(),
                        serde_json::to_value(shared_edit_owner_groups(&report))?,
                    );
                value
                    .as_object_mut()
                    .expect("lease plan is an object")
                    .insert(
                        "coordination_history".into(),
                        serde_json::to_value(coordination_history_drilldown(parsed.session))?,
                    );
                if let Some(coverage) = coverage {
                    value
                        .as_object_mut()
                        .expect("lease plan is an object")
                        .insert("coverage".into(), serde_json::to_value(coverage)?);
                }
                out!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                render_lease_plan(&report, false)?;
                if let Some(coverage) = &coverage {
                    render_lease_coverage(coverage);
                }
            }
        }
        Some("export") => {
            let limit = parsed
                .limit
                .map(|value| value as usize)
                .unwrap_or(crate::DEFAULT_LEASE_ROUTING_EXPORT_LIMIT);
            let report = broker.export_lease_routing(
                crate::LeaseRoutingExportOptions {
                    session_id: parsed.session,
                    queue_entry_id: parsed.entry,
                    limit,
                },
                now_ms(),
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Lease routing for {} (session {}, {} of {} rows):",
                    report.repository.display_slug,
                    report.selector.session_id,
                    report.leases.len(),
                    report.total_matching
                );
                for lease in &report.leases {
                    let routes = if lease.routing_categories.is_empty() {
                        "unrouted".into()
                    } else {
                        lease.routing_categories.join(",")
                    };
                    out!(
                        "  {} [{} / {} / {}] routes={}{}",
                        lease.path,
                        lease.path_kind.as_str(),
                        lease.lease_kind.as_str(),
                        lease.state.as_str(),
                        routes,
                        if lease.conflicting_session_ids.is_empty() {
                            String::new()
                        } else {
                            format!(
                                " conflicts=s{}",
                                lease
                                    .conflicting_session_ids
                                    .iter()
                                    .map(i64::to_string)
                                    .collect::<Vec<_>>()
                                    .join(",s")
                            )
                        }
                    );
                }
                if report.truncated {
                    out!(
                        "  truncated: increase --limit up to {}",
                        crate::MAX_LEASE_ROUTING_EXPORT_LIMIT
                    );
                }
            }
        }
        Some("release") => {
            let path = parsed
                .positional
                .get(1)
                .ok_or(UsageError::Message("release requires a path".into()))?;
            let session = parsed.session.ok_or(UsageError::Message(
                "release requires --session <id>".into(),
            ))?;
            broker.store().release_explicit_lease(session, path)?;
            if parsed.json {
                out!("{{\"released\":{}}}", serde_json::to_string(path)?);
            } else {
                out!("Session {session} released {path}.");
            }
        }
        Some("request-release") => {
            let path = parsed.positional.get(1).ok_or(UsageError::Message(
                "request-release requires a path".into(),
            ))?;
            let session = parsed.session.ok_or(UsageError::Message(
                "request-release requires --session <id>".into(),
            ))?;
            let reason = parsed.reason.as_deref().ok_or(UsageError::Message(
                "request-release requires --reason <why>".into(),
            ))?;
            let requests = broker.request_lease_release(session, path, reason)?;
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({ "requests": requests }))?
                );
            } else {
                for request in &requests {
                    out!(
                        "Request {}: session {} asked session {} to release {} [{}].",
                        request.request_id,
                        request.requester_session_id,
                        request.holder_session_id,
                        request.path,
                        request.state.as_str()
                    );
                }
                out!(
                    "These requests are optional heads-ups: keep working in your own worktree and do not wait for a reply. The holder may ignore them, and a path lease never blocks your edits or submit. Coordinate with the holder only if you change the same lines."
                );
            }
        }
        Some(action @ ("ack" | "decline")) => {
            let request_id = parsed
                .positional
                .get(1)
                .and_then(|id| id.parse::<i64>().ok())
                .filter(|id| *id > 0)
                .ok_or_else(|| {
                    UsageError::Message(format!("{action} requires a positive request id"))
                })?;
            let session = parsed.session.ok_or_else(|| {
                UsageError::Message(format!("{action} requires --session <holder>"))
            })?;
            let request = if action == "ack" {
                broker.ack_lease_release(session, request_id)?
            } else {
                let reason = parsed.reason.as_deref().ok_or(UsageError::Message(
                    "decline requires --reason <why>".into(),
                ))?;
                broker.decline_lease_release(session, request_id, reason)?
            };
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&request)?);
            } else {
                out!(
                    "Request {} is {}: {}.",
                    request.request_id,
                    request.state.as_str(),
                    request.path
                );
            }
        }
        Some("wait") => {
            let path = parsed
                .positional
                .get(1)
                .ok_or(UsageError::Message("wait requires a path".into()))?;
            let session = parsed
                .session
                .ok_or(UsageError::Message("wait requires --session <id>".into()))?;
            let timeout = std::time::Duration::from_secs(parsed.timeout_seconds.unwrap_or(300));
            let path = crate::broker::normalize_lease_path(path)
                .map_err(|error| UsageError::Message(error.to_string()))?;
            let started = std::time::Instant::now();
            let progress_interval = std::time::Duration::from_secs(2);
            let mut next_progress = progress_interval;
            // Listed by `broker status` from the first progress line until the
            // wait ends, however it ends.
            let mut registration: Option<crate::waiters::WaitRegistration> = None;
            let (outcome, code, requests) = loop {
                broker.grant_stale_lease_requests()?;
                let mine: Vec<_> = broker
                    .lease_release_requests()?
                    .into_iter()
                    .filter(|request| {
                        request.requester_session_id == session && request.path == path
                    })
                    .collect();
                let held: Vec<_> = broker
                    .store()
                    .active_leases()?
                    .into_iter()
                    .filter(|lease| {
                        lease.session_id != session
                            && crate::leases::paths_overlap(&path, &lease.path)
                    })
                    .collect();
                // Only each holder's latest request counts: an outcome a newer
                // request superseded no longer answers the wait.
                let latest_is = |state| {
                    mine.iter().any(|request| {
                        request.state == state
                            && !mine.iter().any(|newer| {
                                newer.holder_session_id == request.holder_session_id
                                    && newer.request_id > request.request_id
                            })
                    })
                };
                if held.is_empty() {
                    if latest_is(crate::lease_requests::RequestState::Granted) {
                        break ("granted", crate::exit_status::LEASE_WAIT_GRANTED, mine);
                    }
                    break ("released", crate::exit_status::SUCCESS, mine);
                }
                if latest_is(crate::lease_requests::RequestState::Declined) {
                    break ("declined", crate::exit_status::LEASE_WAIT_DECLINED, mine);
                }
                if latest_is(crate::lease_requests::RequestState::Cancelled) {
                    break ("cancelled", crate::exit_status::LEASE_WAIT_CANCELLED, mine);
                }
                let elapsed = started.elapsed();
                if elapsed >= next_progress {
                    let mut holders = Vec::with_capacity(held.len());
                    for lease in &held {
                        let holder = format!(
                            "holder session {} owns {} (lease age {})",
                            lease.session_id,
                            lease.path,
                            crate::operations::humanize_duration(
                                now_ms().saturating_sub(lease.created_at).max(0) as u64 / 1_000
                            ),
                        );
                        eprintln!(
                            "[coordination] still waiting for lease {path}: {holder}; waited {}",
                            crate::operations::humanize_duration(elapsed.as_secs())
                        );
                        holders.push(holder);
                    }
                    let holders = holders.join("; ");
                    match registration.as_mut() {
                        Some(registration) => registration.update_holder(&holders),
                        None => {
                            registration = Some(crate::waiters::WaitRegistration::start(
                                broker.main_root(),
                                Some(session),
                                crate::waiters::WAIT_LEASE,
                                &path,
                                &holders,
                            ));
                        }
                    }
                    next_progress = elapsed + progress_interval;
                }
                if elapsed >= timeout {
                    break ("timeout", crate::exit_status::LEASE_WAIT_TIMED_OUT, mine);
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            };
            drop(registration);
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "path": path,
                        "outcome": outcome,
                        "requests": requests,
                    }))?
                );
            } else {
                out!("{path}: {outcome}");
            }
            if code != crate::exit_status::SUCCESS {
                return Err(UsageError::SilentExit(code));
            }
        }
        Some("explain") => {
            let filters = parsed
                .positional
                .get(1..)
                .unwrap_or_default()
                .iter()
                .map(|path| crate::broker::normalize_lease_path(path))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| UsageError::Message(error.to_string()))?;
            let views: Vec<_> = broker
                .lease_liveness(now_ms())?
                .into_iter()
                .filter(|view| {
                    filters.is_empty()
                        || filters
                            .iter()
                            .any(|path| crate::leases::paths_overlap(path, &view.path))
                })
                .collect();
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({ "leases": views }))?
                );
            } else if views.is_empty() {
                out!("No active leases.");
            } else {
                for view in &views {
                    let evidence = &view.liveness_evidence;
                    out!(
                        "session {:<4} {:<9} {:<8} {}{}",
                        view.session_id,
                        view.kind.as_str(),
                        view.liveness.as_str(),
                        view.path,
                        if evidence.holds {
                            ""
                        } else {
                            " (no longer conflicts)"
                        }
                    );
                    out!(
                        "    basis: {}{}{}",
                        evidence.basis,
                        evidence
                            .holder_pid
                            .map(|pid| format!("; holder pid {pid}"))
                            .unwrap_or_default(),
                        evidence
                            .grace_ends_at
                            .map(|at| format!("; grace ends at {at}"))
                            .unwrap_or_default(),
                    );
                }
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown leases action {other:?} — expected claim, plan, explain, request-release, ack, decline, wait, export, or release"
            )));
        }
    }
    Ok(())
}
