//! Advice on leftover integration work and stalled submissions.

use super::*;

pub(super) fn leftover_integration_advice(
    repo: &GitRepo,
    integration_head: &str,
    (baseline_ref, baseline_head): (&str, &str),
    assessment: Option<&crate::IntegrationDriftAssessment>,
    local_default: Option<&crate::merge::IntegrationAheadOfLocalDefault>,
) -> Result<Option<StatusAdvice>, BrokerOpError> {
    // `HEAD` means no `origin/HEAD` names a published branch; measuring
    // against the checkout would call every unpublished commit leftover.
    // With nothing published at all, the local default branch sessions are
    // cut from is the branch integration's commits are measured against.
    let tracked;
    let (baseline_ref, baseline_head) = if baseline_ref == "HEAD" {
        let Some(upstream) = repo.tracking_upstream() else {
            return Ok(local_default.map(local_default_leftover_advice));
        };
        tracked = upstream;
        (tracked.0.as_str(), tracked.1.as_str())
    } else {
        (baseline_ref, baseline_head)
    };
    if integration_head == baseline_head
        || repo.is_ancestor_checked(integration_head, baseline_head)?
    {
        return Ok(None);
    }
    let count = repo.commit_count_between(baseline_head, integration_head)?;
    let upstream = baseline_ref
        .strip_prefix("refs/remotes/")
        .or_else(|| baseline_ref.strip_prefix("refs/heads/"))
        .unwrap_or(baseline_ref);
    let stale_only = assessment.filter(|assessment| assessment.stale_only);
    let mut summary = format!(
        "integration carries {count} {} {upstream} lacks; local promotion was removed, so no \
         session owns {} and nothing (no submit, no pull-request merge) will move integration \
         again: reconcile to drop what landed and ship the rest through a pull request",
        plural_word(count as usize, "commit", "commits"),
        if count == 1 { "it" } else { "them" }
    );
    if let Some(assessment) = assessment {
        summary.push_str("; ");
        summary.push_str(&assessment.explanation);
    }
    Ok(Some(StatusAdvice {
        id: "integration.leftover-work",
        severity: if stale_only.is_some() {
            StatusAdviceSeverity::Notice
        } else {
            StatusAdviceSeverity::Warning
        },
        reason: "a verify-only integration branch holds commits the published branch lacks",
        summary,
        session_id: None,
        queue_entry_id: None,
        evidence: vec![
            format!("integration: {}", short_commit(integration_head)),
            format!("{upstream}: {}", short_commit(baseline_head)),
        ],
        commands: vec![format!(
            "aethyme broker advanced integration reconcile --upstream {upstream} --dry-run"
        )],
    }))
}

/// The `integration.leftover-work` row for a repository with no fetched
/// default branch, measured against the local default branch sessions are cut
/// from.
fn local_default_leftover_advice(
    ahead: &crate::merge::IntegrationAheadOfLocalDefault,
) -> StatusAdvice {
    let default = &ahead.default_branch;
    StatusAdvice {
        id: "integration.leftover-work",
        severity: StatusAdviceSeverity::Warning,
        reason: "an integration branch holds commits the local default branch lacks, and no \
                 default branch is fetched",
        summary: format!(
            "{} carries {} {} {default} lacks and no default branch is fetched; local \
             promotion was removed, so no session owns {} and nothing will move {} again. \
             Sessions are cut from {default}, so submit verifies against {default}, not {}: \
             reconcile to drop what landed and ship the rest through a pull request",
            ahead.branch,
            ahead.ahead,
            plural_word(ahead.ahead as usize, "commit", "commits"),
            if ahead.ahead == 1 { "it" } else { "them" },
            ahead.branch,
            ahead.branch,
        ),
        session_id: None,
        queue_entry_id: None,
        evidence: vec![
            format!("integration: {}", short_commit(&ahead.integration)),
            format!("{default}: {}", short_commit(&ahead.default_commit)),
        ],
        commands: vec![ahead.reconcile_command()],
    }
}

/// One warning per submit that is gone or has made no progress for
/// [`crate::SUBMIT_STALL_AFTER`]. A submit that is only waiting in line keeps
/// reporting and never appears here.
pub(super) fn stalled_submit_advice(submits: &[crate::InFlightSubmit]) -> Vec<StatusAdvice> {
    submits
        .iter()
        .filter(|submit| submit.possibly_stalled)
        .map(|submit| {
            let silent = crate::submit_progress::duration_label(submit.last_progress_age_ms);
            StatusAdvice {
                id: "submit.possibly-stalled",
                severity: StatusAdviceSeverity::Warning,
                reason: "a broker submit has stopped reporting progress",
                summary: if submit.alive {
                    format!(
                        "session {}'s submit has made no progress for {silent} (phase: {})",
                        submit.session_id, submit.phase
                    )
                } else {
                    format!(
                        "session {}'s submit process {} is gone; it stopped during: {}",
                        submit.session_id, submit.pid, submit.phase
                    )
                },
                session_id: Some(submit.session_id),
                queue_entry_id: None,
                evidence: vec![format!("last progress: {}", submit.last_progress)],
                commands: vec![format!(
                    "aethyme broker submit --session {}",
                    submit.session_id
                )],
            }
        })
        .collect()
}
