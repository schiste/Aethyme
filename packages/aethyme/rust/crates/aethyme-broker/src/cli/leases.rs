//! `broker leases`, `note`, `advisories` and `exposures`: what sessions claim and tell each other.

use super::*;

#[derive(Debug, serde::Serialize)]
struct SharedEditOwnerGroup {
    session_id: i64,
    owner_status: crate::SessionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner_context: Option<String>,
    owner_worktree: String,
    claims: Vec<SharedEditOwnerClaim>,
    safe_next_actions: Vec<String>,
}

#[derive(Debug, serde::Serialize)]
struct SharedEditOwnerClaim {
    requested_path: String,
    lease_path: String,
    relation: crate::LeaseOverlapRelation,
    kind: crate::LeaseKind,
    expires_at: Option<i64>,
}

#[derive(Debug, serde::Serialize)]
struct CoordinationHistoryDrilldown {
    loaded: bool,
    release_requests_command: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes_command: Option<String>,
}

fn shared_edit_owner_groups(report: &crate::LeasePlan) -> Vec<SharedEditOwnerGroup> {
    let mut groups = std::collections::BTreeMap::new();
    for path in &report.paths {
        for overlap in &path.conflicts {
            let owner = groups
                .entry(overlap.session_id)
                .or_insert_with(|| SharedEditOwnerGroup {
                    session_id: overlap.session_id,
                    owner_status: overlap.owner_status,
                    owner_context: overlap.owner_context.clone(),
                    owner_worktree: overlap.owner_worktree.clone(),
                    claims: Vec::new(),
                    safe_next_actions: Vec::new(),
                });
            owner.claims.push(SharedEditOwnerClaim {
                requested_path: path.path.clone(),
                lease_path: overlap.path.clone(),
                relation: overlap.relation,
                kind: overlap.kind,
                expires_at: overlap.expires_at,
            });
            for action in &overlap.safe_next_actions {
                if !owner.safe_next_actions.contains(action) {
                    owner.safe_next_actions.push(action.clone());
                }
            }
        }
    }
    groups.into_values().collect()
}

fn coordination_history_drilldown(session_id: Option<i64>) -> CoordinationHistoryDrilldown {
    CoordinationHistoryDrilldown {
        loaded: false,
        release_requests_command: "aethyme broker status --full --json",
        notes_command: session_id
            .map(|id| format!("aethyme broker advanced note list --session {id}")),
    }
}

pub(super) fn render_lease_plan(report: &crate::LeasePlan, json: bool) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(report)?);
        return Ok(());
    }

    for path in &report.paths {
        out!(
            "{} — {}",
            path.path,
            if path.would_conflict {
                "would conflict"
            } else {
                "clear"
            }
        );
        for (label, overlaps) in [("owned", &path.owned), ("conflict", &path.conflicts)] {
            for overlap in overlaps {
                let owner = match &overlap.owner_context {
                    Some(context) => format!("{} [{}]", overlap.owner_status.as_str(), context),
                    None => overlap.owner_status.as_str().to_string(),
                };
                out!(
                    "  {label:<8} {:<9} session {:<4} {:<9} {} (expires {}; owner {} at {})",
                    match overlap.relation {
                        crate::LeaseOverlapRelation::Exact => "exact",
                        crate::LeaseOverlapRelation::Directory => "directory",
                    },
                    overlap.session_id,
                    overlap.kind.as_str(),
                    overlap.path,
                    overlap
                        .expires_at
                        .map(|expiry| expiry.to_string())
                        .unwrap_or_else(|| "never".to_string()),
                    owner,
                    overlap.owner_worktree,
                );
                if label == "conflict" {
                    if let Some(changes) = &overlap.other_changes {
                        out!("{}", crate::overlap_diff::render(changes, "      "));
                    }
                    for action in &overlap.safe_next_actions {
                        out!("    next: {action}");
                    }
                }
            }
        }
        if path.owned.is_empty() && path.conflicts.is_empty() {
            out!("  no active overlaps");
        }
    }
    let owners = shared_edit_owner_groups(report);
    if !owners.is_empty() {
        out!("Shared edit owners (grouped from this lease snapshot):");
        for owner in owners {
            let context = owner
                .owner_context
                .as_deref()
                .map(|value| format!(" [{value}]"))
                .unwrap_or_default();
            out!(
                "  session {} — {}{} at {}",
                owner.session_id,
                owner.owner_status.as_str(),
                context,
                owner.owner_worktree
            );
            for claim in &owner.claims {
                out!(
                    "    requested {} overlaps {} {} {} lease (expires {})",
                    claim.requested_path,
                    match claim.relation {
                        crate::LeaseOverlapRelation::Exact => "exact",
                        crate::LeaseOverlapRelation::Directory => "directory",
                    },
                    claim.kind.as_str(),
                    claim.lease_path,
                    claim
                        .expires_at
                        .map(|expiry| expiry.to_string())
                        .unwrap_or_else(|| "never".to_string()),
                );
            }
            for action in &owner.safe_next_actions {
                out!("    next: {action}");
            }
        }
        out!(
            "  Coordination history was not loaded: inspect `aethyme broker status --full --json` for release requests and `aethyme broker advanced note list --session <id>` for messages."
        );
    }
    Ok(())
}

fn render_lease_coverage(report: &crate::leases::LeaseCoverageReport) {
    out!(
        "Lease coverage for session {}: {} path(s) without an explicit note of intent (optional; editing needs none)",
        report.session_id,
        report.missing_count
    );
    for entry in &report.paths {
        if let Some(claim) = &entry.covered_by {
            out!(
                "  {} — covered by {} lease {}",
                entry.path,
                if claim.ends_with('/') {
                    "recursive directory"
                } else {
                    "exact"
                },
                claim
            );
            continue;
        }
        if entry.ignored {
            out!("  {} — ignored by lease rules; no claim needed", entry.path);
            continue;
        }

        out!("  {} — no explicit note of intent (optional)", entry.path);
        if let Some(claim) = &entry.exact_claim {
            let claim = crate::broker::shell_quote(claim);
            out!(
                "    optional exact claim: aethyme broker advanced leases claim {} --session {}",
                claim,
                report.session_id
            );
        }
        if let Some(claim) = &entry.recursive_claim {
            let claim = crate::broker::shell_quote(claim);
            out!(
                "    optional recursive claim: aethyme broker advanced leases claim {} --session {}",
                claim,
                report.session_id
            );
        }
    }
}

pub(super) fn render_lease_overlaps(overlaps: &[crate::LeaseBlocker]) {
    for overlap in overlaps {
        out!(
            "  note: {}",
            crate::lease_wording::path_overlap(
                &format!("session {} [{}]", overlap.session_id, overlap.kind.as_str()),
                &overlap.path,
                overlap.reason.as_deref()
            )
        );
        if let Some(changes) = &overlap.other_changes {
            out!("{}", crate::overlap_diff::render(changes, "    "));
        }
    }
}

pub(super) fn render_planned_explicit_leases(leases: &[crate::Lease]) {
    if leases.is_empty() {
        return;
    }
    out!("Planned explicit leases:");
    for lease in leases {
        out!("  {}", lease.path);
    }
}

pub(super) fn advisory_text(value: &str) -> String {
    serde_json::to_string(value).expect("serializing advisory text cannot fail")
}

pub(super) fn render_advisory(advisory: &crate::Advisory) {
    out!(
        "Advisory {}: {} [{} / {}]",
        advisory.id,
        advisory_text(&advisory.identity),
        advisory.severity.as_str(),
        advisory.resolution_state.as_str(),
    );
    out!(
        "Session: {}",
        advisory
            .session_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "none".into())
    );
    out!(
        "Queue entry: {}",
        advisory
            .queue_entry_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "none".into())
    );
    out!(
        "Integration SHA: {}",
        advisory.integration_sha.as_deref().unwrap_or("none")
    );
    out!("Created: {}", advisory.created_at);
    out!(
        "Acknowledged: {}",
        advisory
            .acknowledged_at
            .map(|time| time.to_string())
            .unwrap_or_else(|| "no".into())
    );
    out!(
        "Suppressed: {}",
        advisory
            .suppressed_at
            .map(|time| time.to_string())
            .unwrap_or_else(|| "no".into())
    );
    out!(
        "Resolved: {}",
        advisory
            .resolved_at
            .map(|time| time.to_string())
            .unwrap_or_else(|| "no".into())
    );
    if let Some(evidence) = advisory.resolution_evidence.as_deref() {
        out!("Resolution evidence: {}", advisory_text(evidence));
    }
    if !advisory.paths.is_empty() {
        out!("Paths:");
        for path in &advisory.paths {
            out!("  - {}", advisory_text(path));
        }
    }
    if !advisory.evidence.is_empty() {
        out!("Evidence:");
        for evidence in &advisory.evidence {
            out!(
                "  - {}: {}",
                advisory_text(&evidence.kind),
                advisory_text(&evidence.summary)
            );
        }
    }
    if advisory.resolution_state == crate::AdvisoryResolutionState::Outstanding {
        out!(
            "Acknowledge: aethyme broker advanced advisories ack {}",
            advisory.id
        );
        if advisory.audience == crate::AdvisoryAudience::Maintainer {
            out!(
                "Suppress: aethyme broker advanced advisories suppress {}",
                advisory.id
            );
        }
    }
}

pub(super) fn parse_advisory_id(value: Option<&String>, usage: &str) -> Result<i64, UsageError> {
    let id = value
        .ok_or_else(|| UsageError::Message(usage.into()))?
        .parse::<i64>()
        .map_err(|_| {
            UsageError::Message(format!("advisory id must be a positive integer; {usage}"))
        })?;
    if id <= 0 {
        return Err(UsageError::Message(format!(
            "advisory id must be a positive integer; {usage}"
        )));
    }
    Ok(id)
}

/// The refusals of `broker leases` that read only the parsed arguments, with
/// the messages each action gives. They run before the broker opens: a
/// writable open runs startup maintenance, which a refused command must not
/// trigger.
fn validate_leases_arguments(parsed: &Parsed) -> Result<(), UsageError> {
    let action = parsed.positional.first().map(String::as_str);
    let path = |message: &str| {
        parsed
            .positional
            .get(1)
            .map(|_| ())
            .ok_or_else(|| UsageError::Message(message.into()))
    };
    let session = |message: &str| {
        parsed
            .session
            .map(|_| ())
            .ok_or_else(|| UsageError::Message(message.into()))
    };
    match action {
        None | Some("export") => {}
        Some("claim") => {
            path("claim requires a path")?;
            session("claim requires --session <id>")?;
        }
        Some("plan") => {
            if parsed.positional.len() < 2 {
                return Err(UsageError::Message(
                    "plan requires at least one path".into(),
                ));
            }
        }
        Some("release") => {
            path("release requires a path")?;
            session("release requires --session <id>")?;
        }
        Some("request-release") => {
            path("request-release requires a path")?;
            session("request-release requires --session <id>")?;
            if parsed.reason.is_none() {
                return Err(UsageError::Message(
                    "request-release requires --reason <why>".into(),
                ));
            }
        }
        Some(action @ ("ack" | "decline")) => {
            if parsed
                .positional
                .get(1)
                .and_then(|id| id.parse::<i64>().ok())
                .is_none_or(|id| id <= 0)
            {
                return Err(UsageError::Message(format!(
                    "{action} requires a positive request id"
                )));
            }
            session(&format!("{action} requires --session <holder>"))?;
            if action == "decline" && parsed.reason.is_none() {
                return Err(UsageError::Message(
                    "decline requires --reason <why>".into(),
                ));
            }
        }
        Some("wait") => {
            let path = parsed
                .positional
                .get(1)
                .ok_or(UsageError::Message("wait requires a path".into()))?;
            session("wait requires --session <id>")?;
            crate::broker::normalize_lease_path(path)
                .map_err(|error| UsageError::Message(error.to_string()))?;
        }
        Some("explain") => {
            for path in parsed.positional.get(1..).unwrap_or_default() {
                crate::broker::normalize_lease_path(path)
                    .map_err(|error| UsageError::Message(error.to_string()))?;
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

/// `broker leases`.
pub(super) fn run_leases(parsed: Parsed) -> Result<(), UsageError> {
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

/// The refusals of `broker advisories` that read only the parsed arguments,
/// with the messages each action gives. They run before the broker opens, whose
/// startup maintenance a refused command must not trigger.
fn validate_advisories_arguments(parsed: &Parsed) -> Result<(), UsageError> {
    let id = |usage: &str| {
        if parsed.positional.len() != 2 {
            return Err(UsageError::Message(usage.into()));
        }
        parse_advisory_id(parsed.positional.get(1), usage).map(|_| ())
    };
    match parsed.positional.first().map(String::as_str) {
        Some("list") if parsed.positional.len() != 1 => Err(UsageError::Message(
            "usage: aethyme broker advanced advisories list [--all] [--json]".into(),
        )),
        Some("metrics") if parsed.positional.len() != 1 => Err(UsageError::Message(
            "usage: aethyme broker advanced advisories metrics [--json]".into(),
        )),
        Some("list" | "metrics") => Ok(()),
        Some("show") => id(ADVISORIES_SHOW_USAGE),
        Some("ack") => id(ADVISORIES_ACK_USAGE),
        Some("suppress") => id(ADVISORIES_SUPPRESS_USAGE),
        Some(other) => Err(UsageError::Message(format!(
            "unknown advisories action {other:?} — expected list, show, ack, suppress, or metrics"
        ))),
        None => Err(UsageError::Message(
            "advisories requires an action: list, show, ack, suppress, or metrics".into(),
        )),
    }
}

/// `broker advisories`.
pub(super) fn run_advisories(parsed: Parsed) -> Result<(), UsageError> {
    validate_advisories_arguments(&parsed)?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match parsed.positional.first().map(String::as_str) {
        Some("list") => {
            if parsed.positional.len() != 1 {
                return Err(UsageError::Message(
                    "usage: aethyme broker advanced advisories list [--all] [--json]".into(),
                ));
            }
            if !parsed.read_only_snapshot {
                broker.refresh_maintainer_recommendations()?;
            }
            let report = broker.advisory_list(parsed.all)?;
            if !parsed.read_only_snapshot {
                broker.record_advisories_shown(
                    &report.advisories,
                    crate::AdvisoryDeliverySurface::Inventory,
                )?;
            }
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else if report.advisories.is_empty() {
                out!("No outstanding advisories.");
            } else {
                out!(
                    "{:<5} {:<11} {:<9} {:<14} IDENTITY",
                    "ID",
                    "AUDIENCE",
                    "SEVERITY",
                    "STATE"
                );
                for advisory in &report.advisories {
                    out!(
                        "{:<5} {:<11} {:<9} {:<14} {}",
                        advisory.id,
                        advisory.audience.as_str(),
                        advisory.severity.as_str(),
                        advisory.resolution_state.as_str(),
                        advisory_text(&advisory.identity),
                    );
                }
                out!("Outstanding: {}", report.outstanding_count);
            }
        }
        Some("show") => {
            if parsed.positional.len() != 2 {
                return Err(UsageError::Message(ADVISORIES_SHOW_USAGE.into()));
            }
            let id = parse_advisory_id(parsed.positional.get(1), ADVISORIES_SHOW_USAGE)?;
            let advisory = broker.advisory(id)?;
            if !parsed.read_only_snapshot {
                broker.record_advisories_shown(
                    std::slice::from_ref(&advisory),
                    crate::AdvisoryDeliverySurface::Inventory,
                )?;
            }
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&advisory)?);
            } else {
                render_advisory(&advisory);
            }
        }
        Some("ack") => {
            if parsed.positional.len() != 2 {
                return Err(UsageError::Message(ADVISORIES_ACK_USAGE.into()));
            }
            let id = parse_advisory_id(parsed.positional.get(1), ADVISORIES_ACK_USAGE)?;
            let advisory = broker.acknowledge_advisory(id)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&advisory)?);
            } else {
                out!(
                    "Acknowledged advisory {}: {}",
                    advisory.id,
                    advisory_text(&advisory.identity)
                );
                out!("Projection refreshed: {}", crate::BROKER_ADVISORY_RELPATH);
            }
        }
        Some("suppress") => {
            if parsed.positional.len() != 2 {
                return Err(UsageError::Message(ADVISORIES_SUPPRESS_USAGE.into()));
            }
            let id = parse_advisory_id(parsed.positional.get(1), ADVISORIES_SUPPRESS_USAGE)?;
            let advisory = broker.suppress_maintainer_advisory(id)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&advisory)?);
            } else {
                out!(
                    "Suppressed maintainer advisory {}: {}",
                    advisory.id,
                    advisory_text(&advisory.identity)
                );
            }
        }
        Some("metrics") => {
            if parsed.positional.len() != 1 {
                return Err(UsageError::Message(
                    "usage: aethyme broker advanced advisories metrics [--json]".into(),
                ));
            }
            let summary = broker.advisory_delivery_summary()?;
            let metrics = broker.advisory_delivery_metrics()?;
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "schema_version": 1,
                        "summary": summary,
                        "metrics": metrics,
                    }))?
                );
            } else {
                out!(
                    "Advisory delivery: {} shown, {} actioned, {} displays across {} surfaces.",
                    summary.shown_advisories,
                    summary.actioned_advisories,
                    summary.total_shows,
                    summary.surface_rows,
                );
                for metric in metrics {
                    out!(
                        "  advisory {} / {}: {} display{}{}",
                        metric.advisory_id,
                        metric.surface.as_str(),
                        metric.show_count,
                        if metric.show_count == 1 { "" } else { "s" },
                        metric
                            .action
                            .map(|action| format!("; {}", action.as_str()))
                            .unwrap_or_default(),
                    );
                }
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown advisories action {other:?} — expected list, show, ack, suppress, or metrics"
            )));
        }
        None => {
            return Err(UsageError::Message(
                "advisories requires an action: list, show, ack, suppress, or metrics".into(),
            ));
        }
    }
    Ok(())
}

/// `broker exposures`.
pub(super) fn run_exposures(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| UsageError::Message("exposures requires an action: plan or apply".into()))?;
    // Refuse a malformed command before the writable open below, whose
    // startup maintenance a refused command must not trigger.
    match action {
        "plan" => {}
        "apply" => {
            parsed.session.ok_or_else(|| {
                UsageError::Message("exposures apply requires --session <id>".into())
            })?;
            parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message("exposures apply requires --confirm <sha256>".into())
            })?;
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown exposures action {other:?} — expected plan or apply"
            )));
        }
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match action {
        "plan" => {
            let plan = broker.exposure_reconciliation_plan()?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                out!(
                    "Remote: {} @ {}",
                    plan.remote_default_branch_ref,
                    short_commit(&plan.remote_default_branch_sha)
                );
                out!(
                    "Tracking: {} @ {} ({})",
                    plan.tracking_ref,
                    plan.tracking_sha
                        .as_deref()
                        .map(short_commit)
                        .unwrap_or("missing"),
                    if plan.tracking_matches_remote {
                        "current"
                    } else {
                        "stale or missing"
                    }
                );
                out!(
                    "Exposures: {} contained, {} remaining",
                    plan.contained_exposures.len(),
                    plan.remaining_exposures.len()
                );
                let eligible = plan
                    .advisories
                    .iter()
                    .filter(|advisory| advisory.eligible)
                    .count();
                out!(
                    "Advisories: {} eligible, {} blocked by live leases",
                    eligible,
                    plan.advisories.len().saturating_sub(eligible)
                );
                for refusal in &plan.refusals {
                    out!("Refusal: {refusal}");
                }
                out!("Plan digest: {}", plan.digest);
                if plan.safe {
                    out!(
                        "Apply with: aethyme broker advanced exposures apply --session <id> --confirm {}",
                        plan.digest
                    );
                }
            }
        }
        "apply" => {
            let session = parsed.session.ok_or_else(|| {
                UsageError::Message("exposures apply requires --session <id>".into())
            })?;
            let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message("exposures apply requires --confirm <sha256>".into())
            })?;
            let report = broker.apply_exposure_reconciliation(session, confirm)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Verified {} at {} via operation {}.",
                    report.plan.remote_default_branch_ref,
                    report.plan.remote_default_branch_sha,
                    report.verification_operation.id
                );
                out!(
                    "Resolved {} exposure(s) and {} advisory record(s).",
                    report.resolved_exposures.len(),
                    report.resolved_advisories.len()
                );
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown exposures action {other:?} — expected plan or apply"
            )));
        }
    }
    Ok(())
}

/// The refusals of `broker note` that read only the parsed arguments, in the
/// order and with the messages its handler gives. They run before the broker
/// opens, whose startup maintenance a refused command must not trigger.
fn validate_note_arguments(parsed: &Parsed) -> Result<(), UsageError> {
    let require = |present: bool, message: &str| {
        if present {
            Ok(())
        } else {
            Err(UsageError::Message(message.into()))
        }
    };
    let single = parsed.positional.len() == 1;
    match parsed.positional.first().map(String::as_str) {
        Some("send") if single && parsed.note_from.is_some() => {
            if parsed.session.is_some() {
                return Err(UsageError::Message(
                    "note send takes --session <sender> or --from automation:<name>, not both"
                        .into(),
                ));
            }
            require(
                parsed.to_session.is_some(),
                "note send requires --to-session <recipient>",
            )?;
            require(
                parsed.message.is_some(),
                "note send requires --message <text>",
            )
        }
        Some("send") if single => {
            if parsed.fingerprint.is_some() {
                return Err(UsageError::Message(
                    "--fingerprint applies only to note send --from automation:<name>".into(),
                ));
            }
            require(
                parsed.session.is_some(),
                "note send requires --session <sender>",
            )?;
            require(
                parsed.to_session.is_some(),
                "note send requires --to-session <recipient>",
            )?;
            require(
                parsed.message.is_some(),
                "note send requires --message <text>",
            )
        }
        Some("list") if single => require(
            parsed.session.is_some(),
            "note list requires --session <recipient>",
        ),
        Some("ack") if single => {
            require(
                parsed.session.is_some(),
                "note ack requires --session <recipient>",
            )?;
            if parsed.automation_note_id.is_some() {
                if parsed.note_id.is_some() {
                    return Err(UsageError::Message(
                        "note ack takes --id or --automation-id, not both".into(),
                    ));
                }
                return Ok(());
            }
            require(
                parsed.note_id.is_some(),
                "note ack requires --id <note-id> or --automation-id <note-id>",
            )
        }
        Some(other) => Err(UsageError::Message(format!(
            "unknown note action {other:?} — expected send, list, or ack"
        ))),
        None => Err(UsageError::Message(
            "note requires an action: send, list, or ack".into(),
        )),
    }
}

/// `broker note`.
pub(super) fn run_note(parsed: Parsed) -> Result<(), UsageError> {
    validate_note_arguments(&parsed)?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match parsed.positional.first().map(String::as_str) {
        Some("send") if parsed.positional.len() == 1 && parsed.note_from.is_some() => {
            if parsed.session.is_some() {
                return Err(UsageError::Message(
                    "note send takes --session <sender> or --from automation:<name>, not both"
                        .into(),
                ));
            }
            let sender = parsed.note_from.as_deref().unwrap_or_default();
            let recipient = parsed.to_session.ok_or_else(|| {
                UsageError::Message("note send requires --to-session <recipient>".into())
            })?;
            let message = parsed
                .message
                .as_deref()
                .ok_or_else(|| UsageError::Message("note send requires --message <text>".into()))?;
            let sent = broker.send_automation_note(
                sender,
                recipient,
                message,
                parsed.fingerprint.as_deref(),
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&sent)?);
            } else if sent.deduplicated {
                out!(
                    "Automation note {} from {} to session {} is still unread; not sent again.",
                    sent.note.id,
                    sent.note.sender,
                    sent.note.recipient_session_id
                );
            } else {
                out!(
                    "Sent automation note {} from {} to session {}.",
                    sent.note.id,
                    sent.note.sender,
                    sent.note.recipient_session_id
                );
            }
        }
        Some("send") if parsed.positional.len() == 1 => {
            if parsed.fingerprint.is_some() {
                return Err(UsageError::Message(
                    "--fingerprint applies only to note send --from automation:<name>".into(),
                ));
            }
            let sender = parsed.session.ok_or_else(|| {
                UsageError::Message("note send requires --session <sender>".into())
            })?;
            let recipient = parsed.to_session.ok_or_else(|| {
                UsageError::Message("note send requires --to-session <recipient>".into())
            })?;
            let message = parsed
                .message
                .as_deref()
                .ok_or_else(|| UsageError::Message("note send requires --message <text>".into()))?;
            let note = broker.send_session_note(sender, recipient, message)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&note)?);
            } else {
                out!(
                    "Sent broker note {} from session {} to session {}.",
                    note.id,
                    note.sender_session_id,
                    note.recipient_session_id
                );
            }
        }
        Some("list") if parsed.positional.len() == 1 => {
            let recipient = parsed.session.ok_or_else(|| {
                UsageError::Message("note list requires --session <recipient>".into())
            })?;
            let list = broker.session_note_list(recipient)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&list)?);
            } else if list.notes.is_empty() && list.automation_notes.is_empty() {
                out!("No broker notes for session {recipient}.");
            } else {
                let state = |acknowledged: Option<i64>| {
                    if acknowledged.is_some() {
                        "acknowledged"
                    } else {
                        "unread"
                    }
                };
                out!("{:<6} {:<24} {:<14} MESSAGE", "ID", "FROM", "STATE");
                for note in &list.notes {
                    out!(
                        "{:<6} {:<24} {:<14} {}",
                        note.id,
                        format!("session {}", note.sender_session_id),
                        state(note.acknowledged_at),
                        note.message
                    );
                }
                for note in &list.automation_notes {
                    out!(
                        "{:<6} {:<24} {:<14} {}",
                        format!("a{}", note.id),
                        note.sender,
                        state(note.acknowledged_at),
                        note.message
                    );
                }
                out!("Unread: {}", list.unread_count);
                if !list.automation_notes.is_empty() {
                    out!("Acknowledge an aN row with --automation-id N.");
                }
            }
        }
        Some("ack") if parsed.positional.len() == 1 => {
            let recipient = parsed.session.ok_or_else(|| {
                UsageError::Message("note ack requires --session <recipient>".into())
            })?;
            if let Some(note_id) = parsed.automation_note_id {
                if parsed.note_id.is_some() {
                    return Err(UsageError::Message(
                        "note ack takes --id or --automation-id, not both".into(),
                    ));
                }
                let note = broker.acknowledge_automation_note(recipient, note_id)?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&note)?);
                } else {
                    out!("Acknowledged automation note {}.", note.id);
                }
                return Ok(());
            }
            let note_id = parsed.note_id.ok_or_else(|| {
                UsageError::Message(
                    "note ack requires --id <note-id> or --automation-id <note-id>".into(),
                )
            })?;
            let note = broker.acknowledge_session_note(recipient, note_id)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&note)?);
            } else {
                out!("Acknowledged broker note {}.", note.id);
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown note action {other:?} — expected send, list, or ack"
            )));
        }
        None => {
            return Err(UsageError::Message(
                "note requires an action: send, list, or ack".into(),
            ));
        }
    }
    Ok(())
}

/// `broker ownership`: named operations a session declared it is driving.
pub(super) fn run_ownership(parsed: Parsed) -> Result<(), UsageError> {
    // Refuse a malformed command before the writable open below, whose
    // startup maintenance a refused command must not trigger.
    match parsed.positional.first().map(String::as_str) {
        None | Some("list") => {}
        Some(verb @ ("claim" | "release")) => {
            if parsed.positional.get(1).is_none() {
                return Err(UsageError::Message(
                    "ownership claim/release requires a name".into(),
                ));
            }
            if parsed.session.is_none() {
                return Err(UsageError::Message(format!(
                    "ownership {verb} requires --session <id>"
                )));
            }
            if verb == "claim" && parsed.reason.is_none() {
                return Err(UsageError::Message(
                    "ownership claim requires --reason <what it is for>".into(),
                ));
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown ownership action {other:?} — expected list, claim, or release"
            )));
        }
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let name = || {
        parsed
            .positional
            .get(1)
            .ok_or_else(|| UsageError::Message("ownership claim/release requires a name".into()))
    };
    let session = |verb: &str| {
        parsed
            .session
            .ok_or_else(|| UsageError::Message(format!("ownership {verb} requires --session <id>")))
    };
    match parsed.positional.first().map(String::as_str) {
        None | Some("list") => {
            let claims = broker.ownership_claims_snapshot()?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&claims)?);
            } else if claims.is_empty() {
                out!("No ownership claims.");
            } else {
                let now = now_ms();
                for view in &claims {
                    out!(
                        "{:?} held by {} — {}, last active {} ago",
                        view.claim.name,
                        crate::ownership::describe_holder(view),
                        if view.working {
                            "working".to_string()
                        } else {
                            view.holder_status.as_str().to_string()
                        },
                        crate::ownership::age_label(now - view.last_active_at)
                    );
                    out!("  purpose: {}", view.claim.purpose);
                    if let Some(reason) = view.last_operation_reason.as_deref() {
                        out!("  last coordinated operation: {reason}");
                    }
                }
            }
        }
        Some("claim") => {
            let name = name()?;
            let session = session("claim")?;
            let purpose = parsed.reason.as_deref().ok_or_else(|| {
                UsageError::Message("ownership claim requires --reason <what it is for>".into())
            })?;
            let report = broker.claim_ownership(session, name, purpose)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else if report.already_held {
                out!(
                    "Session {session} already holds {:?}; purpose updated.",
                    report.name
                );
            } else {
                out!("Session {session} claimed {:?}.", report.name);
                if let Some(previous) = &report.replaced {
                    out!(
                        "  took over from {} ({}, last active {} ago): {}",
                        crate::ownership::describe_holder(previous),
                        previous.holder_status.as_str(),
                        crate::ownership::age_label(now_ms() - previous.last_active_at),
                        previous.claim.purpose
                    );
                }
            }
        }
        Some("release") => {
            let name = name()?;
            let session = session("release")?;
            broker.release_ownership(session, name)?;
            if parsed.json {
                out!("{{\"released\":{}}}", serde_json::to_string(name.trim())?);
            } else {
                out!("Session {session} released {:?}.", name.trim());
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown ownership action {other:?} — expected list, claim, or release"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned_path(
        requested_path: &str,
        lease_path: &str,
        relation: crate::LeaseOverlapRelation,
        action: &str,
    ) -> crate::LeasePathPlan {
        crate::LeasePathPlan {
            path: requested_path.into(),
            owned: Vec::new(),
            conflicts: vec![crate::LeasePlanOverlap {
                other_changes: None,
                relation,
                session_id: 7,
                path: lease_path.into(),
                kind: crate::LeaseKind::Explicit,
                expires_at: None,
                owner_status: crate::SessionStatus::Active,
                owner_worktree: "/worktrees/owner".into(),
                owner_activity_at: 123,
                owner_pid_alive: Some(true),
                owner_context: Some("repo / task".into()),
                liveness: None,
                liveness_evidence: None,
                safe_next_actions: vec![action.into()],
            }],
            would_conflict: true,
        }
    }

    #[test]
    fn lease_plan_groups_shared_owners_without_loading_history() {
        let action = "aethyme broker advanced note send --to-session 7 --message <reason>";
        let plan = crate::LeasePlan {
            session_id: Some(5),
            paths: vec![
                planned_path(
                    "src/a.rs",
                    "src/a.rs",
                    crate::LeaseOverlapRelation::Exact,
                    action,
                ),
                planned_path(
                    "src/b.rs",
                    "src/",
                    crate::LeaseOverlapRelation::Directory,
                    action,
                ),
            ],
            would_conflict: true,
        };

        let owners = shared_edit_owner_groups(&plan);
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[0].session_id, 7);
        assert_eq!(owners[0].claims.len(), 2);
        assert_eq!(owners[0].safe_next_actions, vec![action]);
        assert_eq!(owners[0].claims[0].requested_path, "src/a.rs");
        assert_eq!(owners[0].claims[0].lease_path, "src/a.rs");
        assert_eq!(owners[0].claims[1].requested_path, "src/b.rs");
        assert_eq!(owners[0].claims[1].lease_path, "src/");
        let encoded = serde_json::to_value(&owners).unwrap();
        assert_eq!(encoded[0]["owner_status"], "active");
        assert_eq!(encoded[0]["claims"][1]["relation"], "directory");
        assert_eq!(encoded[0]["safe_next_actions"][0], action);

        let history = serde_json::to_value(coordination_history_drilldown(Some(5))).unwrap();
        assert_eq!(history["loaded"], false);
        assert_eq!(
            history["release_requests_command"],
            "aethyme broker status --full --json"
        );
        assert_eq!(
            history["notes_command"],
            "aethyme broker advanced note list --session 5"
        );
    }

    #[derive(Debug, PartialEq, Eq)]
    struct OwnershipListDbState {
        origin: String,
        status: String,
        pid: Option<i64>,
        updated_at: i64,
        last_activity_at: i64,
        event_count: i64,
        lease_count: i64,
        claim_count: i64,
    }

    fn ownership_list_db_state(
        database: &std::path::Path,
        session_id: i64,
    ) -> OwnershipListDbState {
        let connection = rusqlite::Connection::open(database).unwrap();
        connection
            .query_row(
                "SELECT origin, status, pid, updated_at, last_activity_at,
                        (SELECT COUNT(*) FROM events WHERE session_id = s.id),
                        (SELECT COUNT(*) FROM leases WHERE session_id = s.id),
                        (SELECT COUNT(*) FROM ownership_claims WHERE session_id = s.id)
                   FROM sessions s
                  WHERE id = ?1",
                [session_id],
                |row| {
                    Ok(OwnershipListDbState {
                        origin: row.get(0)?,
                        status: row.get(1)?,
                        pid: row.get(2)?,
                        updated_at: row.get(3)?,
                        last_activity_at: row.get(4)?,
                        event_count: row.get(5)?,
                        lease_count: row.get(6)?,
                        claim_count: row.get(7)?,
                    })
                },
            )
            .unwrap()
    }

    #[test]
    fn read_only_ownership_list_preserves_dead_spawned_session_state() {
        const CHILD_ENV: &str = "AETHYME_OWNERSHIP_LIST_READ_ONLY_CHILD";
        if std::env::var_os(CHILD_ENV).is_some() {
            let args = [
                "ownership".to_owned(),
                "list".to_owned(),
                "--json".to_owned(),
            ];
            super::super::run_inner(&args, &super::super::CompatibilityMode::Normal)
                .expect("ownership list must work against a query-only snapshot");

            let repository = std::env::current_dir().unwrap();
            let mut snapshot = crate::Broker::open_snapshot(&repository).unwrap();
            let query_only: bool = snapshot
                .store()
                .connection()
                .pragma_query_value(None, "query_only", |row| row.get(0))
                .unwrap();
            assert!(
                query_only,
                "the CLI list fixture must use a query-only database"
            );
            assert!(
                snapshot.ownership_claims_snapshot().unwrap().is_empty(),
                "the dead spawned session's claim is no longer current"
            );
            return;
        }

        fn isolate_git_environment(command: &mut std::process::Command) {
            command
                .env("GIT_NO_REPLACE_OBJECTS", "1")
                .env("GIT_NO_LAZY_FETCH", "1")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env_remove("GIT_GRAFT_FILE");
            for name in [
                "GIT_DIR",
                "GIT_COMMON_DIR",
                "GIT_WORK_TREE",
                "GIT_INDEX_FILE",
                "GIT_OBJECT_DIRECTORY",
                "GIT_OBJECT_DIRECTORY_RELATIVE",
                "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                "GIT_NAMESPACE",
                "GIT_REPLACE_REF_BASE",
                "GIT_SHALLOW_FILE",
                "GIT_CEILING_DIRECTORIES",
                "GIT_DISCOVERY_ACROSS_FILESYSTEM",
                "GIT_PREFIX",
                "GIT_CONFIG",
                "GIT_CONFIG_SYSTEM",
                "GIT_CONFIG_GLOBAL",
                "GIT_CONFIG_PARAMETERS",
                "GIT_CONFIG_COUNT",
            ] {
                command.env_remove(name);
            }
            for (name, _) in std::env::vars_os() {
                let name = name.to_string_lossy();
                if name.starts_with("GIT_CONFIG_KEY_") || name.starts_with("GIT_CONFIG_VALUE_") {
                    command.env_remove(name.as_ref());
                }
            }
        }

        fn git(root: &std::path::Path, args: &[&str]) {
            let mut command = std::process::Command::new("git");
            isolate_git_environment(&mut command);
            let output = command
                .args(args)
                .current_dir(root)
                .env("GIT_AUTHOR_NAME", "ownership list test")
                .env("GIT_AUTHOR_EMAIL", "ownership-list@example.invalid")
                .env("GIT_COMMITTER_NAME", "ownership list test")
                .env("GIT_COMMITTER_EMAIL", "ownership-list@example.invalid")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        let repository = tempfile::tempdir().unwrap();
        git(repository.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(repository.path().join("tracked.txt"), "fixture\n").unwrap();
        git(repository.path(), &["add", "tracked.txt"]);
        git(repository.path(), &["commit", "-qm", "fixture"]);

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(repository.path()).unwrap();
        let session = broker
            .start_worktree("read-only ownership list fixture", None)
            .unwrap();
        broker
            .claim_ownership(
                session.id,
                "read-only ownership list fixture",
                "exercise side-effect-free listing",
            )
            .unwrap();
        broker.claim_lease(session.id, "tracked.txt", None).unwrap();

        let database = broker.store().db_path().to_path_buf();
        let dead_pid = i64::from(i32::MAX - 1);
        broker
            .store()
            .connection_mut()
            .execute(
                "UPDATE sessions SET pid = ?1 WHERE id = ?2",
                rusqlite::params![dead_pid, session.id],
            )
            .unwrap();
        let before = ownership_list_db_state(&database, session.id);
        assert_eq!(before.origin, "spawned");
        assert_eq!(before.status, "active");
        assert_eq!(before.pid, Some(dead_pid));

        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        isolate_git_environment(&mut child);
        child
            .arg("read_only_ownership_list_preserves_dead_spawned_session_state")
            .arg("--nocapture")
            .env(CHILD_ENV, "true")
            .current_dir(repository.path());
        broker
            .configure_storage_context_for_child(&mut child)
            .expect("bind the child CLI to fixture-owned storage");
        drop(broker);

        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "read-only ownership list failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            ownership_list_db_state(&database, session.id),
            before,
            "read-only ownership list must not rewrite session, activity, event, lease, or claim state"
        );

        let writable = storage.open(repository.path()).unwrap();
        let before_writable_list = ownership_list_db_state(&database, session.id);
        assert!(
            writable.ownership_claims_snapshot().unwrap().is_empty(),
            "the snapshot API returns the current view on a writable broker too"
        );
        drop(writable);
        assert_eq!(
            ownership_list_db_state(&database, session.id),
            before_writable_list,
            "ownership listing remains observational with a writable store handle"
        );
    }
}
