//! `representation` and the repair report.

use super::*;

pub(in super::super) fn render_repair_report(report: &crate::RepairReport) {
    out!(
        "Repair session {}: {}",
        report.session_id,
        report.action.as_str()
    );
    out!("  source: {}", report.source.as_str());
    if let Some(base) = &report.base {
        out!("  base: {}", &base[..12.min(base.len())]);
    }
    if report.pending_commits.is_empty() {
        out!("  pending commits: none");
    } else {
        out!("  pending commits:");
        for commit in &report.pending_commits {
            out!("    - {commit}");
        }
    }
    out!(
        "  leases refreshed: {}",
        if report.leases_refreshed { "yes" } else { "no" }
    );
    if report.affected_gates.is_empty() {
        out!("  affected gates: none");
    } else {
        out!("  affected gates:");
        for gate in &report.affected_gates {
            match &gate.triggered_by {
                Some(path) => out!("    - {} (triggered by {})", gate.gate, path),
                None => out!("    - {} (always runs)", gate.gate),
            }
        }
    }
    out!("  next: {}", report.next_command);
}

/// `representation scan|status|record` -- the lane for work that reached the
/// default branch through a provider-side merge instead of through submit.
/// Scanning is inspection; recording is the deliberate, digest-bound write that
/// lets such a session close (#152).
pub(in super::super) fn run_representation(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .unwrap_or("scan");
    let session = parsed.session.ok_or(UsageError::Message(
        "representation requires --session <id>".into(),
    ))?;
    // Refuse a malformed command before the writable open below, whose
    // startup maintenance a refused command must not trigger.
    match action {
        "scan" | "status" => {}
        "record" if parsed.confirm.is_none() => {
            return Err(UsageError::Message(
                "representation record requires --confirm <sha256>".into(),
            ));
        }
        "record" => {}
        other => {
            return Err(UsageError::Message(format!(
                "unknown representation action {other:?}; expected scan, status, or record"
            )));
        }
    }
    // `record` is the only writer; scanning must not take the write lock.
    let mut broker = open_broker(action != "record")?;
    match action {
        "scan" | "status" => {
            let scan = broker.scan_session_representation(session)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&scan)?);
            } else {
                render_representation_scan(&scan);
            }
        }
        "record" => {
            let confirm = parsed.confirm.as_deref().ok_or(UsageError::Message(
                "representation record requires --confirm <sha256>".into(),
            ))?;
            let scan = broker.record_session_representation(session, confirm)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&scan)?);
            } else {
                render_representation_scan(&scan);
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown representation action {other:?}; expected scan, status, or record"
            )));
        }
    }
    Ok(())
}

pub(in super::super) fn render_representation_scan(scan: &crate::RepresentationScan) {
    out!(
        "Session {} head {} ({} changed path(s) since {})",
        scan.session_id,
        short(&scan.session_head),
        scan.paths(),
        short(&scan.base)
    );
    if let Some(record) = &scan.existing {
        match record.representing_commit.as_deref() {
            Some(commit) => out!(
                "  recorded: represented by {} on {} ({})",
                short(commit),
                record.representing_ref,
                record.discovery.as_str()
            ),
            None => out!(
                "  recorded: nothing to represent on {} ({})",
                record.representing_ref,
                record.discovery.as_str()
            ),
        }
        return;
    }
    match &scan.search.outcome {
        crate::LandingOutcome::NothingToRepresent => {
            out!(
                "  nothing to represent: this head adds no net change to {}",
                scan.branch
            );
            out!(
                "  next: aethyme broker advanced representation record --session {} --confirm {}",
                scan.session_id,
                scan.digest
            );
        }
        crate::LandingOutcome::Landed(landing) => {
            out!(
                "  landed on {} as {} ({})",
                scan.branch,
                short(&landing.commit),
                landing.subject
            );
            out!(
                "  {} of {} path(s) matched; {} commit(s) examined",
                landing.paths,
                scan.paths(),
                scan.search.examined
            );
            out!(
                "  next: aethyme broker advanced representation record --session {} --confirm {}",
                scan.session_id,
                scan.digest
            );
        }
        crate::LandingOutcome::NotFound { closest } => {
            out!(
                "  NOT represented on {} ({} commit(s) examined{})",
                scan.branch,
                scan.search.examined,
                if scan.search.truncated {
                    ", search truncated"
                } else {
                    ""
                }
            );
            match closest {
                Some(closest) => out!(
                    "  closest was {} ({}): matched {} path(s), missing {}",
                    short(&closest.commit),
                    closest.subject,
                    closest.matched_paths,
                    closest.missing_path
                ),
                None => out!("  no commit on {} carried any of this work", scan.branch),
            }
            out!(
                "  next: aethyme broker submit --session {}",
                scan.session_id
            );
        }
    }
}
