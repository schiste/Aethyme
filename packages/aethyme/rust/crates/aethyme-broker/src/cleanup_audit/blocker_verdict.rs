//! What blocks or allows cleanup of an audited checkout.

use super::*;

pub(super) fn describe_committed(committed: &CommittedWork, target: &AuditTarget) -> String {
    match committed {
        CommittedWork::InTarget {
            evidence,
            landed_by,
        } => match landed_by {
            Some(commit) => format!(
                "committed work is in {} by {} (landed by {})",
                target.proof_ref,
                evidence.as_str(),
                short(commit)
            ),
            None => format!(
                "committed work is in {} by {}",
                target.proof_ref,
                evidence.as_str()
            ),
        },
        CommittedWork::IntegrationOnly { refs } => format!(
            "committed work is on {} but not {}",
            refs.join(", "),
            target.proof_ref
        ),
        CommittedWork::RemoteBranchOnly { refs } => format!(
            "committed work is on remote branch {} but not {} or integration",
            refs.join(", "),
            target.proof_ref
        ),
        CommittedWork::WorktreeOnly { unique_commits } => format!(
            "{unique_commits} commit(s) exist only here, not in {} by ancestry, content or patch",
            target.proof_ref
        ),
        CommittedWork::Unknown { reason } => {
            format!("committed work could not be classified: {reason}")
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn session_blocker(
    session: &Session,
    path: &Path,
    disposition: AuditDisposition,
    checkout: CheckoutState,
    inspection_error: Option<&str>,
    plan_item: Option<&CleanupWorktreePlan>,
    target: &AuditTarget,
    (tracked, untracked): (usize, usize),
    id: i64,
) -> (Option<String>, String) {
    let quoted = format!("'{}'", path.display());
    let (blocker, next) = match disposition {
        AuditDisposition::Live => (
            format!("session {id} is {}", session.status.as_str()),
            format!("aethyme broker finish --session {id}"),
        ),
        AuditDisposition::Dirty => (
            format!("{tracked} tracked change(s) and {untracked} untracked file(s) are not in any commit"),
            format!("git -C {quoted} status --short; commit what matters, then re-run the audit"),
        ),
        AuditDisposition::WorktreeOnly => {
            let head = plan_item
                .and_then(|item| item.provenance.as_ref())
                .map(|provenance| provenance.session_head.clone())
                .unwrap_or_else(|| format!("refs/heads/{}", session.branch));
            (
                "committed work exists only on this checkout or its branch".into(),
                format!(
                    "git log --oneline {}..{head}; deliver it (open a pull request or `aethyme broker submit`) or discard it explicitly with `aethyme broker finish cleanup {id} --force`",
                    short(&target.proof_commit)
                ),
            )
        }
        AuditDisposition::IntegrationOnly => (
            format!(
                "work is on the integration or local branch but not {}, and the cleanup plan does not call it eligible",
                target.proof_ref
            ),
            "aethyme broker status; land the integration work through a pull request, then re-run the audit".into(),
        ),
        AuditDisposition::RemoteBranchOnly => (
            format!(
                "work is on a remote branch but not {}, and the cleanup plan could not verify that branch is current",
                target.proof_ref
            ),
            format!(
                "git fetch origin, check the pull request for {}, then re-run the audit",
                session.branch
            ),
        ),
        AuditDisposition::InTarget => (
            format!(
                "work is in {} by content, but the cleanup plan has no recorded proof ({})",
                target.proof_ref,
                plan_item
                    .map(|item| item.disposition.as_str())
                    .unwrap_or("not in the plan: session is not closed")
            ),
            format!(
                "aethyme broker advanced representation scan --session {id}, then representation record with its digest"
            ),
        ),
        AuditDisposition::MissingCheckoutMetadata => (
            "the directory and branch are gone; only the broker session row remains".into(),
            format!("aethyme broker finish cleanup {id}"),
        ),
        AuditDisposition::UnknownProvenance => (
            match (inspection_error, checkout) {
                (Some(error), _) => format!("checkout could not be inspected: {error}"),
                (None, CheckoutState::MissingGitMetadata) => {
                    "Git no longer registers this directory and no branch records its work".into()
                }
                _ => "nothing records what this checkout held".into(),
            },
            format!("inspect {quoted} by hand before any removal"),
        ),
    };
    (Some(blocker), next)
}

pub(super) fn apply_command(plan: &CleanupPlan) -> String {
    format!(
        "aethyme broker finish cleanup --all-cleaned --apply --confirm {}",
        plan.digest
    )
}

// A lifecycle label is not evidence that work is clean or delivered. An
// uninspected checkout is unknown, never an implicit clean checkout.
pub(super) fn classify_work_state(item: &AuditItem) -> &'static str {
    if item.checkout != CheckoutState::Present || item.head.is_none() {
        return "unknown";
    }
    if item.tracked_changes > 0 || item.untracked_files > 0 {
        return "uncommitted";
    }
    match &item.committed {
        Some(CommittedWork::InTarget { .. }) => "delivered",
        Some(CommittedWork::IntegrationOnly { .. }) => "integration_only",
        Some(CommittedWork::RemoteBranchOnly { .. }) => "remote_branch_only",
        Some(CommittedWork::WorktreeOnly { .. }) => "local_only",
        Some(CommittedWork::Unknown { .. }) | None => "unknown",
    }
}
