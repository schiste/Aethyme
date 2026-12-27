//! Checking resolutions of unrecorded commits.

use super::*;

pub(super) fn validate_unrecorded_resolutions(
    repo: &crate::git::GitRepo,
    main_root: &Path,
    remote: &str,
    loaded: Option<&LoadedOperatorResolutions>,
    plan: &mut IntegrationReconcilePlan,
    upstream_head: &str,
) -> Result<Vec<String>, BrokerOpError> {
    let unrecorded: BTreeSet<String> = plan
        .commits
        .iter()
        .filter(|commit| {
            commit.origin == IntegrationReconcileCommitOrigin::UnrecordedIntegrationCommit
        })
        .map(|commit| commit.commit.clone())
        .collect();
    let Some(loaded) = loaded else {
        return Ok(unrecorded.into_iter().collect());
    };
    for commit in loaded.unrecorded_resolutions.keys() {
        if !unrecorded.contains(commit) {
            return Err(invalid_resolution(
                &loaded.path,
                format!(
                    "unrecorded integration commit {commit} is not present in the current reconciliation plan"
                ),
            ));
        }
    }

    let mut missing = Vec::new();
    for commit in plan.commits.iter_mut().filter(|commit| {
        commit.origin == IntegrationReconcileCommitOrigin::UnrecordedIntegrationCommit
    }) {
        let Some(resolution) = loaded.unrecorded_resolutions.get(&commit.commit) else {
            missing.push(commit.commit.clone());
            continue;
        };
        let names_tracking =
            resolution.tracked_branch.is_some() || resolution.pull_request.is_some();
        if names_tracking
            && resolution.disposition != IntegrationReconcileUnrecordedDisposition::TrackedElsewhere
        {
            return Err(invalid_resolution(
                &loaded.path,
                format!(
                    "unrecorded integration commit {} uses {} and must not name tracked_branch or pull_request",
                    commit.commit,
                    resolution.disposition.as_str()
                ),
            ));
        }
        let mut tracked_elsewhere = None;
        match resolution.disposition {
            IntegrationReconcileUnrecordedDisposition::PreserveAndReplay => {
                if resolution.upstream_commit.is_some() {
                    return Err(invalid_resolution(
                        &loaded.path,
                        format!(
                            "unrecorded integration commit {} uses preserve_and_replay and must not name upstream_commit",
                            commit.commit
                        ),
                    ));
                }
            }
            IntegrationReconcileUnrecordedDisposition::ReplacedByExactUpstreamSha => {
                let Some(replacement) = resolution.upstream_commit.as_deref() else {
                    return Err(invalid_resolution(
                        &loaded.path,
                        format!(
                            "unrecorded integration commit {} uses replaced_by_exact_upstream_sha and must name upstream_commit",
                            commit.commit
                        ),
                    ));
                };
                if replacement.len() != 40
                    || !replacement.bytes().all(|byte| byte.is_ascii_hexdigit())
                    || !repo.is_ancestor(replacement, upstream_head)
                {
                    return Err(invalid_resolution(
                        &loaded.path,
                        format!(
                            "unrecorded integration commit {} replacement {} is not one exact full SHA reachable from current upstream {}",
                            commit.commit, replacement, upstream_head
                        ),
                    ));
                }
            }
            IntegrationReconcileUnrecordedDisposition::DropBecauseContentEmpty => {
                if !commit.content_empty {
                    return Err(invalid_resolution(
                        &loaded.path,
                        format!(
                            "unrecorded integration commit {} is not content-empty and cannot use drop_because_content_empty",
                            commit.commit
                        ),
                    ));
                }
                if resolution.upstream_commit.is_some() {
                    return Err(invalid_resolution(
                        &loaded.path,
                        format!(
                            "unrecorded integration commit {} uses drop_because_content_empty and must not name upstream_commit",
                            commit.commit
                        ),
                    ));
                }
            }
            IntegrationReconcileUnrecordedDisposition::TrackedElsewhere => {
                if resolution.upstream_commit.is_some() {
                    return Err(invalid_resolution(
                        &loaded.path,
                        format!(
                            "unrecorded integration commit {} uses tracked_elsewhere and must not name upstream_commit",
                            commit.commit
                        ),
                    ));
                }
                let evidence = prove_tracked_elsewhere(
                    repo,
                    main_root,
                    remote,
                    upstream_head,
                    commit,
                    resolution,
                )
                .map_err(|reason| {
                    invalid_resolution(
                        &loaded.path,
                        format!(
                            "unrecorded integration commit {} cannot use tracked_elsewhere: {reason}",
                            commit.commit
                        ),
                    )
                })?;
                tracked_elsewhere = Some(evidence);
            }
        }
        commit.unrecorded_resolution = Some(IntegrationReconcileUnrecordedResolutionAudit {
            disposition: resolution.disposition,
            upstream_commit: resolution.upstream_commit.clone(),
            tracked_elsewhere,
            operator: loaded.operator.clone(),
            reason: resolution.reason.trim().to_string(),
            resolution_file: loaded.path.clone(),
        });
    }
    Ok(missing)
}
