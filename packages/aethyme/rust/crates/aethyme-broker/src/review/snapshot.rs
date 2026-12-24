//! Loading what the review provider says about a pull request.

use super::*;

pub fn load_review_provider_snapshot(
    cwd: &Path,
    repository: &str,
    pr_number: i64,
    policy: &ReviewPolicy,
) -> Result<ReviewProviderSnapshot, BrokerOpError> {
    load_review_provider_snapshot_native(cwd, repository, pr_number, policy, None)
}

/// Preserve ordinary aggregate review semantics with a native finite reader.
pub(crate) fn load_review_provider_snapshot_bounded(
    cwd: &Path,
    repository: &str,
    pr_number: i64,
    policy: &ReviewPolicy,
    budget: std::time::Duration,
) -> Result<ReviewProviderSnapshot, BrokerOpError> {
    load_review_provider_snapshot_native(cwd, repository, pr_number, policy, Some(budget))
}

fn load_review_provider_snapshot_native(
    cwd: &Path,
    repository: &str,
    pr_number: i64,
    policy: &ReviewPolicy,
    budget: Option<std::time::Duration>,
) -> Result<ReviewProviderSnapshot, BrokerOpError> {
    if pr_number <= 0 {
        return review_error("pull request number must be positive");
    }
    let target = crate::resolve_github_target(repository, &[])?;
    let mut command = Command::new("gh");
    command
        .args([
            "pr",
            "view",
            &pr_number.to_string(),
            "--repo",
            &target.display_slug,
            "--json",
            "number,baseRefName,headRefOid,state,isDraft,reviewDecision",
        ])
        .current_dir(cwd);
    let output = if let Some(budget) = budget {
        command
            .env("GH_HOST", "github.com")
            .env_remove("GH_REPO")
            .env_remove("GH_DEBUG");
        crate::bounded_output::output_within(&mut command, budget)
            .map_err(|_| BrokerOpError::ReviewLifecycle {
                reason: "GitHub review evidence is unavailable".into(),
            })?
            .ok_or_else(|| BrokerOpError::ReviewLifecycle {
                reason: "GitHub review evidence deadline expired".into(),
            })?
    } else {
        command
            .output()
            .map_err(|_| BrokerOpError::ReviewLifecycle {
                reason: "GitHub review evidence is unavailable".into(),
            })?
    };
    if budget.is_some() && output.stdout.len() > 4 * 1024 * 1024 {
        return review_error("GitHub review evidence exceeds response limit");
    }
    if !output.status.success() {
        return review_error("GitHub review evidence is unavailable; no transition was attempted");
    }
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|_| BrokerOpError::ReviewLifecycle {
            reason: "GitHub returned invalid review evidence".into(),
        })?;
    let number = value.get("number").and_then(serde_json::Value::as_i64);
    let target_branch = value.get("baseRefName").and_then(serde_json::Value::as_str);
    let head_sha = value.get("headRefOid").and_then(serde_json::Value::as_str);
    let state = value.get("state").and_then(serde_json::Value::as_str);
    let is_draft = value.get("isDraft").and_then(serde_json::Value::as_bool);
    let (Some(number), Some(target_branch), Some(head_sha), Some(state), Some(is_draft)) =
        (number, target_branch, head_sha, state, is_draft)
    else {
        return review_error("GitHub review evidence omitted required provenance fields");
    };
    if number != pr_number {
        return review_error("GitHub review evidence returned a different pull request number");
    }
    validate_full_sha(head_sha)?;
    let review_decision = value
        .get("reviewDecision")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let satisfaction_evidence = match policy.evidence_adapter {
        ReviewEvidenceAdapter::GithubApproval => ReviewSatisfactionEvidence::GithubApproval {
            satisfied: review_decision.as_deref() == Some("APPROVED"),
            review_decision: review_decision.clone(),
        },
        ReviewEvidenceAdapter::GithubCheckRun => load_check_run_evidence(
            cwd,
            &target.display_slug,
            head_sha,
            policy
                .evidence_check_name
                .as_deref()
                .expect("validated check name"),
            policy
                .evidence_app_slug
                .as_deref()
                .expect("validated app slug"),
        )?,
    };
    Ok(ReviewProviderSnapshot {
        repository: target.coordination_key,
        pr_number,
        target_branch: target_branch.into(),
        head_sha: head_sha.into(),
        state: state.into(),
        is_draft,
        review_decision,
        satisfaction_evidence,
    })
}
