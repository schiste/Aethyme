//! Building the replayed layer and its ref updates.

use super::*;

pub(super) fn build_candidate_layer(
    repo: &crate::git::GitRepo,
    queue: &[MergeQueueEntry],
    common_base: &str,
    unrecorded_commits: &[String],
    old_integration: &str,
) -> Result<CandidateLayer, BrokerOpError> {
    // Every promoted entry ever recorded is a candidate when integration
    // still reaches it, so ancestry and first parents are read in one Git
    // process each rather than per entry (#460).
    let reachable: BTreeSet<String> = repo
        .reachable_commits(old_integration)?
        .into_iter()
        .collect();
    let promoted: Vec<(MergeQueueEntry, String)> = queue
        .iter()
        .filter(|&entry| entry.status == MergeStatus::Promoted)
        .filter_map(|entry| {
            let merge_commit = promoted_commit(entry)?;
            reachable
                .contains(&merge_commit)
                .then(|| (entry.clone(), merge_commit))
        })
        .collect();
    let merge_commits: Vec<String> = promoted.iter().map(|(_, commit)| commit.clone()).collect();
    let shapes = repo.commit_shapes(&merge_commits)?;
    let mut candidates = Vec::new();
    for (entry, merge_commit) in promoted {
        // A parentless commit falls back to the per-commit read, which fails
        // exactly as it did before batching.
        let old_parent = match shapes
            .get(&merge_commit)
            .and_then(|shape| shape.parents.first())
        {
            Some(parent) => parent.clone(),
            None => repo.first_parent(&merge_commit)?,
        };
        let files = repo.changed_between(&old_parent, &merge_commit)?;
        candidates.push(Candidate {
            entry,
            merge_commit,
            old_parent,
            files,
        });
    }

    let integration_layer =
        repo.first_parent_commits_between_oldest(common_base, old_integration)?;
    let positions: BTreeMap<String, usize> = integration_layer
        .iter()
        .enumerate()
        .map(|(index, commit)| (commit.clone(), index))
        .collect();
    let recorded: BTreeSet<&str> = candidates
        .iter()
        .map(|candidate| candidate.merge_commit.as_str())
        .collect();
    let described_unrecorded: BTreeSet<&str> =
        unrecorded_commits.iter().map(String::as_str).collect();
    let described_chain_is_complete = integration_layer.iter().all(|commit| {
        recorded.contains(commit.as_str()) || described_unrecorded.contains(commit.as_str())
    });
    candidates.sort_by_key(|candidate| {
        positions
            .get(&candidate.merge_commit)
            .copied()
            .unwrap_or(usize::MAX)
    });

    Ok(CandidateLayer {
        candidates,
        integration_layer,
        described_chain_is_complete,
    })
}

pub(super) fn promoted_commit(entry: &MergeQueueEntry) -> Option<String> {
    let details: serde_json::Value = serde_json::from_str(entry.details_json.as_deref()?).ok()?;
    details.get("commit")?.as_str().map(str::to_string)
}

pub(super) fn reconciliation_updates(
    branch: &str,
    upstream_ref: &str,
    entries: &[IntegrationReconcileEntry],
) -> Vec<ReconciliationQueueUpdate> {
    entries
        .iter()
        .filter_map(|entry| {
            let (status, details, replayed_commit) = match entry.classification {
                IntegrationReconcileClassification::AlreadyLanded
                | IntegrationReconcileClassification::SupersededUpstream => {
                    let details = crate::events::merge_externally_landed_payload(
                        branch,
                        &entry.old_merge_commit,
                        entry.classification.as_str(),
                        upstream_ref,
                        entry.upstream_landing.as_deref(),
                        entry.operator_resolution.as_ref().map(|resolution| {
                            crate::events::OperatorResolutionPayload {
                                operator: &resolution.operator,
                                reason: &resolution.reason,
                                resolution_file: &resolution.resolution_file,
                                upstream_commit: &resolution.upstream_commit,
                                old_integration: &resolution.old_integration,
                            }
                        }),
                    );
                    (MergeStatus::ExternallyLanded, details, None)
                }
                IntegrationReconcileClassification::StillPending => {
                    let replayed = entry.replayed_commit.clone()?;
                    let details = serde_json::json!({
                        "branch": branch,
                        "commit": replayed,
                        "reconciled_from": entry.old_merge_commit,
                        "upstream_ref": upstream_ref,
                    })
                    .to_string();
                    (MergeStatus::Promoted, details, Some(replayed))
                }
                IntegrationReconcileClassification::GenuinelyConflicting
                | IntegrationReconcileClassification::Ambiguous => return None,
            };
            Some(ReconciliationQueueUpdate {
                queue_entry_id: entry.queue_entry_id,
                status,
                merged_tree: None,
                details_json: details,
                classification: entry.classification.as_str().to_string(),
                old_merge_commit: entry.old_merge_commit.clone(),
                upstream_landing: entry.upstream_landing.clone(),
                replayed_commit,
            })
        })
        .collect()
}
