//! Building the resolution template.

use super::*;

pub(super) fn build_resolution_template(
    options: &IntegrationReconcileOptions,
    upstream_head: &str,
    old_integration: &str,
    loaded: Option<&LoadedOperatorResolutions>,
    plan: &IntegrationReconcilePlan,
    entries: &[IntegrationReconcileEntry],
) -> Option<IntegrationReconcileResolutionTemplate> {
    let mut recorded = BTreeMap::new();
    if let Some(loaded) = loaded {
        for resolution in loaded.resolutions.values() {
            recorded.insert(
                resolution.queue_entry_id,
                IntegrationReconcileRecordedResolutionTemplate {
                    queue_entry_id: resolution.queue_entry_id,
                    old_merge_commit: resolution.old_merge_commit.clone(),
                    classification: Some(resolution.classification),
                    reason: Some(resolution.reason.trim().to_string()),
                },
            );
        }
    }
    for entry in entries.iter().filter(|entry| {
        matches!(
            entry.classification,
            IntegrationReconcileClassification::Ambiguous
                | IntegrationReconcileClassification::GenuinelyConflicting
        )
    }) {
        recorded.entry(entry.queue_entry_id).or_insert_with(|| {
            IntegrationReconcileRecordedResolutionTemplate {
                queue_entry_id: entry.queue_entry_id,
                old_merge_commit: entry.old_merge_commit.clone(),
                classification: None,
                reason: None,
            }
        });
    }

    let mut unrecorded = BTreeMap::new();
    if let Some(loaded) = loaded {
        for resolution in loaded.unrecorded_resolutions.values() {
            unrecorded.insert(
                resolution.integration_commit.clone(),
                IntegrationReconcileUnrecordedResolutionTemplate {
                    integration_commit: resolution.integration_commit.clone(),
                    disposition: Some(resolution.disposition),
                    upstream_commit: resolution.upstream_commit.clone(),
                    tracked_branch: resolution.tracked_branch.clone(),
                    pull_request: resolution.pull_request,
                    reason: Some(resolution.reason.trim().to_string()),
                },
            );
        }
    }
    for commit in plan.commits.iter().filter(|commit| {
        commit.origin == IntegrationReconcileCommitOrigin::UnrecordedIntegrationCommit
    }) {
        unrecorded.entry(commit.commit.clone()).or_insert_with(|| {
            IntegrationReconcileUnrecordedResolutionTemplate {
                integration_commit: commit.commit.clone(),
                disposition: None,
                upstream_commit: None,
                tracked_branch: None,
                pull_request: None,
                reason: None,
            }
        });
    }
    if recorded.is_empty() && unrecorded.is_empty() {
        return None;
    }

    let document = IntegrationReconcileResolutionTemplateDocument {
        schema_version: 2,
        upstream_ref: options.upstream.clone(),
        upstream_commit: upstream_head.to_string(),
        old_integration: old_integration.to_string(),
        operator: loaded.map(|loaded| loaded.operator.clone()),
        resolutions: recorded.into_values().collect(),
        unrecorded_resolutions: unrecorded.into_values().collect(),
    };
    let complete = document.operator.is_some()
        && document.resolutions.iter().all(|resolution| {
            resolution.classification.is_some()
                && resolution
                    .reason
                    .as_deref()
                    .is_some_and(|reason| !reason.trim().is_empty())
        })
        && document.unrecorded_resolutions.iter().all(|resolution| {
            resolution.disposition.is_some()
                && resolution
                    .reason
                    .as_deref()
                    .is_some_and(|reason| !reason.trim().is_empty())
                && match resolution.disposition {
                    Some(IntegrationReconcileUnrecordedDisposition::ReplacedByExactUpstreamSha) => {
                        resolution.upstream_commit.is_some()
                    }
                    Some(
                        IntegrationReconcileUnrecordedDisposition::PreserveAndReplay
                        | IntegrationReconcileUnrecordedDisposition::DropBecauseContentEmpty,
                    ) => resolution.upstream_commit.is_none(),
                    Some(IntegrationReconcileUnrecordedDisposition::TrackedElsewhere) => {
                        resolution.upstream_commit.is_none()
                            && (resolution.tracked_branch.is_some()
                                != resolution.pull_request.is_some())
                    }
                    None => false,
                }
        });
    let recorded_evidence = document
        .resolutions
        .iter()
        .filter_map(|resolution| {
            entries
                .iter()
                .find(|entry| entry.queue_entry_id == resolution.queue_entry_id)
                .map(|entry| IntegrationReconcileRecordedResolutionEvidence {
                    queue_entry_id: entry.queue_entry_id,
                    old_merge_commit: entry.old_merge_commit.clone(),
                    files: entry.files.clone(),
                    conflicts: entry.conflicts.clone(),
                    evidence: entry.evidence.clone(),
                })
        })
        .collect();
    let unrecorded_evidence = plan
        .commits
        .iter()
        .filter(|commit| {
            commit.origin == IntegrationReconcileCommitOrigin::UnrecordedIntegrationCommit
        })
        .map(|commit| IntegrationReconcileUnrecordedResolutionEvidence {
            integration_commit: commit.commit.clone(),
            content_empty: commit.content_empty,
            equivalence: commit.equivalence,
            matching_commits: commit.matching_commits.clone(),
            files: commit.files.clone(),
        })
        .collect();

    Some(IntegrationReconcileResolutionTemplate {
        document,
        field_contract: IntegrationReconcileResolutionContract {
            schema_version: 2,
            operator: "required; 1-200 non-whitespace bytes".into(),
            reason: "required for every entry; 1-4096 non-whitespace bytes".into(),
            recorded_classification_allowed_values: vec!["superseded_upstream".into()],
            unrecorded_dispositions: vec![
                IntegrationReconcileUnrecordedDispositionRule {
                    value: "preserve_and_replay".into(),
                    upstream_commit: "forbidden".into(),
                    condition: "replay the exact integration delta onto current upstream".into(),
                },
                IntegrationReconcileUnrecordedDispositionRule {
                    value: "replaced_by_exact_upstream_sha".into(),
                    upstream_commit: "required; full SHA reachable from current upstream".into(),
                    condition: "the named upstream commit is the reviewed exact replacement".into(),
                },
                IntegrationReconcileUnrecordedDispositionRule {
                    value: "drop_because_content_empty".into(),
                    upstream_commit: "forbidden".into(),
                    condition: "allowed only when content_empty evidence is true".into(),
                },
                IntegrationReconcileUnrecordedDispositionRule {
                    value: "tracked_elsewhere".into(),
                    upstream_commit: "forbidden".into(),
                    condition: "name exactly one of tracked_branch (a branch pushed to the upstream remote) or pull_request (an open pull request); the commit, or one with the same patch, must be reachable from that branch's remote head, which must be fetched; integration then drops it without replay".into(),
                },
            ],
        },
        recorded_evidence,
        unrecorded_evidence,
        complete,
    })
}
