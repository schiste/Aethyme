//! Submission plans as text.

use super::*;

pub(in super::super) fn render_submission_plan(
    plan: &crate::SubmissionPlan,
    checkout: &crate::GitRepo,
) {
    out!(
        "Planning session {} — HEAD {} against base {}",
        plan.session_id,
        short_sha(&plan.session_head),
        short_sha(&plan.integration_head)
    );
    out!(
        "  recorded baseline: {}",
        plan.recorded_baseline
            .as_deref()
            .map(short_sha)
            .unwrap_or("missing")
    );

    render_submission_group(
        "session-owned commits",
        plan.commits
            .iter()
            .filter(|commit| commit.ownership == crate::SubmissionCommitOwnership::SessionOwned),
        checkout,
    );
    render_submission_group(
        "inherited baseline history (not replayed)",
        plan.commits.iter().filter(|commit| {
            commit.ownership == crate::SubmissionCommitOwnership::InheritedFromRecordedBaseline
        }),
        checkout,
    );
    render_submission_group(
        "ambiguous commits (submission refused)",
        plan.commits.iter().filter(|commit| {
            commit.ownership == crate::SubmissionCommitOwnership::Ambiguous
                || commit.integration_state == crate::SubmissionIntegrationState::Ambiguous
        }),
        checkout,
    );

    out!(
        "  merged-tree delta: {} file(s)",
        plan.merged_tree_paths.len()
    );
    for path in plan.merged_tree_paths.iter().take(10) {
        out!("    {path}");
    }
    if plan.merged_tree_paths.len() > 10 {
        out!("    ... and {} more", plan.merged_tree_paths.len() - 10);
    }
    for warning in &plan.warnings {
        out!("  warning: {warning}");
    }
}

pub(in super::super) fn render_submission_group<'a>(
    label: &str,
    commits: impl Iterator<Item = &'a crate::SubmissionCommitProvenance>,
    checkout: &crate::GitRepo,
) {
    let commits = commits.collect::<Vec<_>>();
    out!("  {label}: {}", commits.len());
    for commit in commits.iter().take(10) {
        let subject = checkout
            .commit_message(&commit.commit)
            .ok()
            .and_then(|message| message.lines().next().map(str::to_string))
            .unwrap_or_else(|| "<subject unavailable>".into());
        let state = match commit.integration_state {
            crate::SubmissionIntegrationState::Pending => "pending replay",
            crate::SubmissionIntegrationState::AlreadyIntegratedByAncestry => {
                "already integrated by ancestry"
            }
            crate::SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity => {
                "already integrated by patch identity"
            }
            crate::SubmissionIntegrationState::Ambiguous => "ambiguous integration identity",
        };
        out!("    {} {subject} [{state}]", short_sha(&commit.commit));
    }
    if commits.len() > 10 {
        out!("    ... and {} more", commits.len() - 10);
    }
}
