//! `broker train`, queue state and exit codes.

use super::*;

/// `broker train` assembles the next locally verified JJ batch and opens one
/// draft PR with the versioned audit contract.
pub(in super::super) fn run_train(parsed: Parsed) -> Result<(), UsageError> {
    if !parsed.positional.is_empty() || parsed.session.is_some() {
        return Err(UsageError::Message(
            "train accepts no positional selectors or --session; candidates come from the Verified queue".into(),
        ));
    }
    let mut broker = open_broker(false)?;
    let report = broker.create_integration_train()?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        out!(
            "Train {}: {} session(s)",
            report.train_id,
            report.session_ids.len()
        );
        out!("  branch: {}", report.branch);
        out!("  base: {}", report.base_target_sha);
        for gate in &report.gate_outcomes {
            out!(
                "  gate {}: {} ({} ms)",
                gate.gate,
                gate.status.as_str(),
                gate.duration_ms.unwrap_or_default()
            );
        }
        out!("  pull request: {}", report.pr_url);
    }
    Ok(())
}

pub(in super::super) fn queue_status_is_current(status: crate::MergeStatus) -> bool {
    matches!(
        status,
        crate::MergeStatus::Submitted
            | crate::MergeStatus::Simulating
            | crate::MergeStatus::Conflict
            | crate::MergeStatus::Verified
    )
}

/// The exit code for a submission, text or `--json`.
///
/// A deferred entry is `Submitted`, so `for_submission` alone would call it a
/// success. It is not: the change was never judged, and exit 0 would tell an
/// agent its work was verified. ENVIRONMENT already means "free the resource
/// and retry without changing code".
pub(super) fn submission_exit_code(outcome: &crate::SubmitOutcome) -> u8 {
    let (code, reason) = if outcome.gate_verification.status
        == crate::SubmissionGateVerificationStatus::Deferred
    {
        (
            crate::exit_status::ENVIRONMENT,
            "gate_verification_deferred",
        )
    } else {
        let code = crate::exit_status::for_submission(outcome.entry.status, &outcome.gate_outcomes);
        let reason = match code {
            crate::exit_status::REFUSED => "submission_conflict",
            crate::exit_status::ENVIRONMENT => "gate_environment_failure",
            crate::exit_status::VERIFICATION_FAILED => "gate_failed",
            _ => "",
        };
        (code, reason)
    };
    if code != crate::exit_status::SUCCESS {
        super::super::telemetry::set_outcome_reason(reason);
    }
    code
}

pub(in super::super) fn render_queue_history(page: &crate::MergeQueueHistoryPage) {
    if page.entries.is_empty() {
        out!("No terminal merge-queue entries in this page.");
    } else {
        out!("{:<4} {:<4} {:<17} HEAD", "ID", "SID", "STATUS");
        for entry in &page.entries {
            out!(
                "{:<4} {:<4} {:<17} {}",
                entry.id,
                entry.session_id,
                entry.status.as_str(),
                short_commit(&entry.head_commit)
            );
        }
    }
    let summary = page
        .terminal_counts
        .iter()
        .map(|item| format!("{} {}", item.status.as_str(), item.count))
        .collect::<Vec<_>>()
        .join(", ");
    out!(
        "Terminal totals: {}",
        if summary.is_empty() { "none" } else { &summary }
    );
    if let Some(before) = page.next_before_id {
        out!("Next: aethyme broker advanced queue history --before {before}");
    }
}
