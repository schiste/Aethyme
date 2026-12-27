//! `broker repair`, `checkpoint` and `queue`.

use super::*;

pub(in super::super) fn run_repair(parsed: Parsed) -> Result<(), UsageError> {
    let session = parsed
        .session
        .ok_or(UsageError::Message("repair requires --session <id>".into()))?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let report = broker.repair(session)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_repair_report(&report);
    }
    Ok(())
}

/// `broker checkpoint`.
pub(in super::super) fn run_checkpoint(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or(UsageError::Message(
            "checkpoint requires plan or apply".into(),
        ))?;
    let session = parsed.session.ok_or(UsageError::Message(
        "checkpoint plan/apply requires --session <id>".into(),
    ))?;
    // Refuse a malformed command before the writable open below, whose
    // startup maintenance a refused command must not trigger.
    match action {
        "plan" => {}
        "apply" if parsed.confirm.is_none() => {
            return Err(UsageError::Message(
                "checkpoint apply requires --confirm <sha256>".into(),
            ));
        }
        "apply" => {}
        other => {
            return Err(UsageError::Message(format!(
                "unknown checkpoint action {other:?} — expected plan or apply"
            )));
        }
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match action {
        "plan" => {
            let report = broker.plan_session_checkpoint_recovery(session)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Checkpoint recovery for session {}: {}",
                    session,
                    if report.safe { "safe" } else { "refused" }
                );
                out!(
                    "  old: {}",
                    report.old_checkpoint.as_deref().unwrap_or("missing")
                );
                out!(
                    "  proposed: {}",
                    report.proposed_checkpoint.as_deref().unwrap_or("missing")
                );
                out!(
                    "  session HEAD: {} ({}; {} ahead, {} behind)",
                    report.session_head,
                    report
                        .integration_relation
                        .map(|relation| relation.as_str())
                        .unwrap_or("unknown"),
                    report.ahead_commits,
                    report.behind_commits
                );
                out!("  pending commits: {}", report.pending_commits.len());
                out!("  preservation branch: {}", report.preservation_branch);
                for refusal in &report.refusals {
                    out!("  refusal: {refusal}");
                }
                if !report.next_actions.is_empty() {
                    out!("  recovery actions:");
                    for action in &report.next_actions {
                        out!("    {}: {}", action.kind, action.command);
                        out!("      {}", action.description);
                    }
                }
                out!("Plan digest: {}", report.digest);
                if report.safe {
                    out!(
                        "Apply with: aethyme broker advanced checkpoint apply --session {} --confirm {}",
                        session,
                        report.digest
                    );
                }
            }
        }
        "apply" => {
            let confirm = parsed.confirm.as_deref().ok_or(UsageError::Message(
                "checkpoint apply requires --confirm <sha256>".into(),
            ))?;
            let report = broker.apply_session_checkpoint_recovery(session, confirm)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Re-anchored session {} at {} after preserving {}.",
                    session,
                    report.accepted_session_head,
                    report.preservation_ref
                );
                out!("Next: aethyme broker submit --session {session}");
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown checkpoint action {other:?} — expected plan or apply"
            )));
        }
    }
    Ok(())
}

/// `broker queue`.
pub(in super::super) fn run_queue(parsed: Parsed) -> Result<(), UsageError> {
    // Refuse malformed selectors before the writable open below, whose
    // startup maintenance a refused command must not trigger.
    if parsed.positional.first().map(String::as_str) == Some("history") {
        if parsed.positional.len() != 1 {
            return Err(UsageError::Message(
                "queue history accepts no positional arguments".into(),
            ));
        }
    } else if !parsed.positional.is_empty() || parsed.limit.is_some() || parsed.before.is_some() {
        return Err(UsageError::Message(
            "queue accepts no selectors; use `queue history [--limit <n>] [--before <id>]`".into(),
        ));
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    if parsed.positional.first().map(String::as_str) == Some("history") {
        if parsed.positional.len() != 1 {
            return Err(UsageError::Message(
                "queue history accepts no positional arguments".into(),
            ));
        }
        let page = broker
            .store()
            .merge_queue_history_page(parsed.limit.unwrap_or(50), parsed.before)?;
        if parsed.json {
            out!("{}", serde_json::to_string_pretty(&page)?);
        } else {
            render_queue_history(&page);
        }
        return Ok(());
    }
    if !parsed.positional.is_empty() || parsed.limit.is_some() || parsed.before.is_some() {
        return Err(UsageError::Message(
            "queue accepts no selectors; use `queue history [--limit <n>] [--before <id>]`".into(),
        ));
    }
    let mut entries = broker.store().merge_queue()?;
    // Watching a submit in flight is the one polling loop agents run,
    // and the bare inventory grows without bound — it reached 13 KB
    // here, paid on every poll. `--active` answers "is it done yet" in
    // the few entries that can still change. The bare command keeps its
    // documented compatibility-inventory shape.
    if parsed.active {
        entries.retain(|entry| {
            matches!(
                entry.status,
                crate::MergeStatus::Submitted
                    | crate::MergeStatus::Simulating
                    | crate::MergeStatus::Verified
                    | crate::MergeStatus::Conflict
            )
        });
    }
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&entries)?);
    } else if entries.is_empty() {
        out!(
            "{}",
            if parsed.active {
                "No queue entry is in flight."
            } else {
                "Merge queue is empty."
            }
        );
    } else {
        out!("{:<4} {:<4} {:<11} HEAD", "ID", "SID", "STATUS");
        for entry in entries {
            out!(
                "{:<4} {:<4} {:<11} {}",
                entry.id,
                entry.session_id,
                entry.status.as_str(),
                &entry.head_commit[..12.min(entry.head_commit.len())]
            );
        }
    }
    Ok(())
}
