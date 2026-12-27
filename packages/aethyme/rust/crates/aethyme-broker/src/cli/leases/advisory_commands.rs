//! `broker advisories` and `broker exposures`.

use super::*;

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
pub(in super::super) fn run_advisories(parsed: Parsed) -> Result<(), UsageError> {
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
pub(in super::super) fn run_exposures(parsed: Parsed) -> Result<(), UsageError> {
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
