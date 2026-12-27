//! `broker cleanup audit` and `jj-workspaces`.

use super::*;

/// `broker cleanup audit`.
pub(super) fn run_cleanup_audit(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() > 1 {
        return Err(UsageError::Message(
            "cleanup audit takes no session id; it audits the whole repository".into(),
        ));
    }
    let broker = match parsed.repository.as_deref() {
        Some(path) => {
            let path = std::path::Path::new(path);
            if !path.is_dir() {
                return Err(UsageError::Message(format!(
                    "cleanup audit --repo takes a local repository path; {} is not a directory",
                    path.display()
                )));
            }
            if parsed.read_only_snapshot {
                crate::Broker::open_snapshot(path)?
            } else {
                crate::Broker::open(path)?
            }
        }
        None => open_broker(parsed.read_only_snapshot)?,
    };
    let audit = broker.cleanup_audit()?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&audit)?);
    } else {
        render_cleanup_audit(&audit, parsed.detail);
    }
    Ok(())
}

/// `broker cleanup jj-workspaces`: read-only, on a snapshot of the broker
/// database, so it can inspect any repository without writing to it.
pub(super) fn run_cleanup_jj_workspaces(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() > 1 {
        return Err(UsageError::Message(
            "cleanup jj-workspaces takes no session id; it reports the whole repository".into(),
        ));
    }
    let broker = match parsed.repository.as_deref() {
        Some(path) => {
            let path = std::path::Path::new(path);
            if !path.is_dir() {
                return Err(UsageError::Message(format!(
                    "cleanup jj-workspaces --repo takes a local repository path; {} is not a directory",
                    path.display()
                )));
            }
            crate::Broker::open_snapshot(path)?
        }
        None => open_broker(true)?,
    };
    let report = {
        let _span = crate::phase_telemetry::span("jj_orphan_workspace_report");
        broker.jj_orphan_workspace_report()
    };
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    out!(
        "JJ workspaces: {} examined, {} would be forgotten (per pass: {})",
        report.examined,
        report.orphans.len(),
        if report.per_pass == 0 {
            "off".to_string()
        } else {
            report.per_pass.to_string()
        }
    );
    for (reason, count) in &report.kept_by_reason {
        out!("  kept {reason}: {count}");
    }
    if let Some(skipped) = &report.skipped {
        out!("  skipped: {skipped}");
    }
    if let Some(error) = &report.error {
        out!("  error: {error}");
    }
    if let Some(failure) = &report.last_removal_forget_failure {
        out!("  last failed forget at checkout removal: {failure}");
    }
    for orphan in &report.orphans {
        out!("  {}  {}", orphan.name, orphan.path.display());
    }
    Ok(())
}

pub(in super::super) fn render_cleanup_audit(audit: &crate::CleanupAudit, detail: bool) {
    let target = &audit.target;
    out!("Cleanup audit: {}", audit.repository);
    out!(
        "  target: {} at {} ({}); local {} {}; integration {} {}",
        target.proof_ref,
        target.proof_commit,
        target.branch_source,
        target.local_ref,
        target.local_commit.as_deref().unwrap_or("(missing)"),
        target.integration_ref,
        target.integration_commit.as_deref().unwrap_or("(missing)"),
    );
    for warning in &audit.warnings {
        out!("  Warning: {warning}");
    }
    out!(
        "  {} item(s): {}",
        audit.summary.item_count,
        audit
            .summary
            .by_disposition
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(name, count)| format!("{name} {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    out!(
        "  work: {}",
        audit
            .summary
            .by_work_state
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(name, count)| format!("{name} {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    out!(
        "  measured: {}; removable now: {} in {} item(s); unmeasured: {}",
        human_bytes(audit.summary.measured_bytes),
        human_bytes(audit.summary.removable_bytes),
        audit.summary.removable_count,
        audit.summary.unmeasured_count,
    );
    render_capped(&audit.items, GC_LIST_CAP, detail, |item| {
        let owner = match &item.owner {
            crate::AuditOwner::Session {
                session_id, status, ..
            } => format!("session {session_id} ({status})"),
            crate::AuditOwner::None => "no session".into(),
        };
        out!(
            "  {}: {} [{}; work: {}] {}{}",
            owner,
            item.disposition.as_str(),
            item.checkout.as_str(),
            item.work_state,
            item.bytes
                .map(human_bytes)
                .unwrap_or_else(|| "size unavailable".into()),
            if item.removable { ", removable" } else { "" },
        );
        if let Some(path) = &item.path {
            out!("    {path}");
        }
        if item.tracked_changes + item.untracked_files > 0 {
            out!(
                "    uncommitted: {} tracked, {} untracked",
                item.tracked_changes,
                item.untracked_files
            );
        }
        for pr in &item.pull_requests {
            out!(
                "    recorded PR: {}#{} (observed: {}; at: {}; merged at: {})",
                pr.repository,
                pr.number,
                pr.observed_state.as_deref().unwrap_or("unknown"),
                pr.observed_at
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "unknown".into()),
                pr.merged_at
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "unknown".into())
            );
        }
        for evidence in &item.evidence {
            out!("    evidence: {evidence}");
        }
        if let Some(blocker) = &item.blocker {
            out!("    blocker: {blocker}");
        }
        out!("    next: {}", item.next_action);
    });
    out!("  cleanup plan digest: {}", audit.cleanup_plan_digest);
    match &audit.apply_command {
        Some(command) => out!("  apply: {command}"),
        None if audit.summary.removable_count > 0 => {
            out!("  apply: withheld (see the warning above)")
        }
        None => out!("  apply: none (nothing the reviewed plan may remove)"),
    }
}
