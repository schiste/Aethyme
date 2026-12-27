//! The digest and refusals of a reviewed plan.

use super::*;

/// The remote an upstream ref such as `origin/main` or
/// `refs/remotes/origin/main` belongs to; `origin` when it names none.
pub(super) fn upstream_remote(upstream: &str) -> String {
    let short = upstream.strip_prefix("refs/remotes/").unwrap_or(upstream);
    match short.split_once('/') {
        Some((remote, _)) if !remote.is_empty() => remote.to_string(),
        _ => "origin".to_string(),
    }
}

pub(super) fn invalid_resolution(path: &str, reason: String) -> BrokerOpError {
    BrokerOpError::InvalidReconciliationResolution {
        path: path.to_string(),
        reason,
    }
}

/// Hash only reviewed, reproducible inputs. Replayed commit IDs are omitted:
/// `git commit-tree` embeds time, so those objects may differ between a
/// dry-run and a later confirmed execution even when every source fact and
/// selected disposition is identical.
pub(super) fn reconciliation_plan_digest(
    report: &IntegrationReconcileReport,
) -> Result<String, BrokerOpError> {
    let commits = report
        .plan
        .commits
        .iter()
        .map(|commit| {
            serde_json::json!({
                "commit": commit.commit,
                "parents": commit.parents,
                "origin": commit.origin,
                "equivalence": commit.equivalence,
                "matching_commits": commit.matching_commits,
                "patch_id": commit.patch_id,
                "files": commit.files,
                "content_empty": commit.content_empty,
                "queue_entry_id": commit.queue_entry_id,
                "session_id": commit.session_id,
                "queue_status": commit.queue_status,
                "unrecorded_resolution": commit.unrecorded_resolution,
            })
        })
        .collect::<Vec<_>>();
    let entries = report
        .entries
        .iter()
        .map(|entry| {
            serde_json::json!({
                "queue_entry_id": entry.queue_entry_id,
                "session_id": entry.session_id,
                "classification": entry.classification,
                "old_merge_commit": entry.old_merge_commit,
                "upstream_landing": entry.upstream_landing,
                "files": entry.files,
                "conflicts": entry.conflicts,
                "evidence": entry.evidence,
                "operator_resolution": entry.operator_resolution,
            })
        })
        .collect::<Vec<_>>();
    let canonical = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "branch": report.branch,
        "upstream_ref": report.upstream_ref,
        "local_main": report.local_main,
        "upstream_head": report.upstream_head,
        "old_integration": report.old_integration,
        "common_base": report.plan.common_base,
        "commits": commits,
        "entries": entries,
    }))?;
    Ok(format!("{:x}", Sha256::digest(canonical)))
}
