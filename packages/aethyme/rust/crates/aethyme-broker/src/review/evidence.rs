//! What a snapshot and its evidence must satisfy.

use super::*;

pub(super) fn validate_snapshot(
    lifecycle: &ReviewLifecycle,
    snapshot: &ReviewProviderSnapshot,
    require_draft: bool,
) -> Result<(), BrokerOpError> {
    validate_snapshot_identity(lifecycle, snapshot)?;
    if require_draft != snapshot.is_draft {
        return review_error(if require_draft {
            "ready transition requires the pull request to still be draft"
        } else {
            "validation unlock requires a non-draft pull request"
        });
    }
    Ok(())
}

pub(super) fn validate_snapshot_identity(
    lifecycle: &ReviewLifecycle,
    snapshot: &ReviewProviderSnapshot,
) -> Result<(), BrokerOpError> {
    if snapshot.repository != lifecycle.repository
        || snapshot.pr_number != lifecycle.pr_number
        || snapshot.target_branch != lifecycle.target_branch
    {
        return review_error(
            "provider evidence does not match the registered repository, PR, and base",
        );
    }
    if snapshot.state != "OPEN" {
        return review_error("pull request is no longer open");
    }
    if snapshot.head_sha != lifecycle.commit_sha {
        return review_error(&format!(
            "pull request head drifted from {} to {}; submit and register the replacement before continuing",
            lifecycle.commit_sha, snapshot.head_sha
        ));
    }
    Ok(())
}

pub(super) fn require_satisfied_evidence(
    snapshot: &ReviewProviderSnapshot,
) -> Result<(), BrokerOpError> {
    if snapshot.satisfaction_evidence.is_satisfied() {
        return Ok(());
    }
    match &snapshot.satisfaction_evidence {
        ReviewSatisfactionEvidence::GithubApproval { .. } => {
            review_error("current provider evidence does not report an approved review decision")
        }
        ReviewSatisfactionEvidence::GithubCheckRun {
            check_name,
            app_slug,
            ..
        } => review_error(&format!(
            "current provider evidence does not report a successful {check_name:?} check from GitHub App {app_slug:?} on the exact pull request head"
        )),
    }
}

pub(super) fn validate_full_sha(value: &str) -> Result<(), BrokerOpError> {
    if value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(())
    } else {
        review_error("review commit provenance must be a full 40-character Git SHA")
    }
}
