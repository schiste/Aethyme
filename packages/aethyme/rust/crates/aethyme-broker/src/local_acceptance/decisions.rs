//! The review decision of the provider.

use super::*;

pub(super) fn review_pass(
    policy: &crate::ReviewPolicy,
    head: &str,
    pr_author: &str,
    aggregate: Option<&str>,
    reviews: &[serde_json::Value],
    checks: &[serde_json::Value],
) -> Result<bool, AcceptanceError> {
    if !policy.enabled {
        return Ok(true);
    }
    match policy.evidence_adapter {
        crate::ReviewEvidenceAdapter::GithubApproval => {
            if aggregate != Some("APPROVED") {
                return Ok(false);
            }
            let mut latest = std::collections::BTreeMap::<u64, (u64, &serde_json::Value)>::new();
            let mut ids = std::collections::BTreeSet::new();
            for review in reviews {
                let rid = review["id"].as_u64().ok_or(AcceptanceError::Unavailable)?;
                let user = review["user"]["id"]
                    .as_u64()
                    .ok_or(AcceptanceError::Unavailable)?;
                if !ids.insert(rid) {
                    return Err(AcceptanceError::Unavailable);
                }
                if review["state"] == "COMMENTED" {
                    continue;
                }
                if latest.get(&user).is_none_or(|(old, _)| rid > *old) {
                    latest.insert(user, (rid, review));
                }
            }
            Ok(latest
                .values()
                .filter(|(_, r)| {
                    r["state"] == "APPROVED"
                        && r["commit_id"] == head
                        && r["user"]["login"].as_str().is_some_and(|u| u != pr_author)
                })
                .count()
                >= policy.required_approvals as usize)
        }
        crate::ReviewEvidenceAdapter::GithubCheckRun => {
            let matching: Vec<_> = checks
                .iter()
                .filter(|c| {
                    c["name"].as_str() == policy.evidence_check_name.as_deref()
                        && c["app"]["slug"].as_str() == policy.evidence_app_slug.as_deref()
                })
                .collect();
            Ok(matching.len() == 1
                && matching[0]["head_sha"] == head
                && matching[0]["status"] == "completed"
                && matching[0]["conclusion"] == "success")
        }
    }
}

pub(super) fn provider_decision(
    pr: &serde_json::Value,
    route: &ProviderRoute,
) -> Result<(ProviderDecision, Option<String>), AcceptanceError> {
    if pr["merged"].as_bool() != Some(true) {
        if pr["merged"].as_bool() != Some(false) {
            return Err(AcceptanceError::Unavailable);
        }
        return Ok((
            if pr["state"] == "closed" {
                ProviderDecision::Rejected
            } else {
                ProviderDecision::Waiting
            },
            None,
        ));
    }
    if pr["state"] != "closed"
        || pr["merged_at"].as_str().is_none_or(str::is_empty)
        || pr["draft"].as_bool() != Some(false)
    {
        return Err(AcceptanceError::Unavailable);
    }
    if let ProviderRoute::Mergify { merger, .. } = route
        && str_at(pr, "/merged_by/login")? != merger
    {
        return Err(invalid("appointed Mergify merger differs"));
    }
    let accepted = str_at(pr, "/merge_commit_sha")?.to_string();
    sha(&accepted)?;
    Ok((ProviderDecision::Accepted, Some(accepted)))
}
