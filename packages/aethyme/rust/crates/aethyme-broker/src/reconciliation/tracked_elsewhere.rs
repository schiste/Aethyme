//! Proving an unrecorded commit survives elsewhere.

use super::*;

/// Prove that an unrecorded integration commit survives outside integration
/// (#464): on a branch the remote reports right now, or on the head of an
/// open pull request. The remote head must already be fetched; containment
/// is the commit's own ancestry or an identical patch on that branch, never a
/// raw diff. Any doubt is a refusal.
pub(super) fn prove_tracked_elsewhere(
    repo: &crate::git::GitRepo,
    main_root: &Path,
    remote: &str,
    upstream_head: &str,
    commit: &IntegrationReconcileCommit,
    resolution: &IntegrationReconcileUnrecordedResolution,
) -> Result<IntegrationReconcileTrackedElsewhere, String> {
    let (branch, pull_request, pull_request_head) =
        match (&resolution.tracked_branch, resolution.pull_request) {
            (Some(branch), None) => (branch.trim().to_string(), None, None),
            (None, Some(number)) => {
                let (branch, head) = open_pull_request_head(main_root, number)?;
                (branch, Some(number), Some(head))
            }
            _ => return Err("name exactly one of tracked_branch or pull_request".into()),
        };
    if branch.is_empty()
        || branch.len() > 255
        || branch.starts_with('-')
        || branch.contains("..")
        || branch
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || "~^:?*[\\".contains(ch))
    {
        return Err(format!("{branch:?} is not a branch name"));
    }
    let remote_commit = repo
        .remote_branch_head(remote, &branch, TRACKED_ELSEWHERE_REMOTE_BUDGET)
        .ok_or_else(|| {
            format!("could not read refs/heads/{branch} on {remote}; it is not proven pushed")
        })?;
    if let Some(head) = pull_request_head
        && head != remote_commit
    {
        return Err(format!(
            "pull request head {head} differs from {remote}/{branch} at {remote_commit}; fetch and retry"
        ));
    }
    if repo.resolve_ref(&remote_commit).is_none() {
        return Err(format!(
            "{remote}/{branch} head {remote_commit} is not in the local object store; run `git fetch {remote}` first"
        ));
    }
    if repo.is_ancestor(&commit.commit, &remote_commit) {
        return Ok(IntegrationReconcileTrackedElsewhere {
            remote: remote.to_string(),
            branch,
            remote_commit,
            pull_request,
            containment: "ancestor",
            matching_commit: commit.commit.clone(),
        });
    }
    let Some(patch_id) = commit.patch_id.as_deref() else {
        return Err(format!(
            "it is not reachable from {remote}/{branch} and has no patch to compare"
        ));
    };
    let base = repo
        .merge_base(upstream_head, &remote_commit)
        .map_err(|error| format!("cannot compare with {remote}/{branch}: {error}"))?;
    let branch_commits = repo
        .first_parent_commits_between_oldest(&base, &remote_commit)
        .map_err(|error| format!("cannot list {remote}/{branch}: {error}"))?;
    let patch_ids = repo
        .first_parent_patch_ids(&branch_commits)
        .map_err(|error| format!("cannot read patches on {remote}/{branch}: {error}"))?;
    let matching_commit = branch_commits
        .iter()
        .find(|candidate| patch_ids.get(*candidate).map(String::as_str) == Some(patch_id))
        .ok_or_else(|| {
            format!("neither it nor an identical patch is on {remote}/{branch} at {remote_commit}")
        })?;
    Ok(IntegrationReconcileTrackedElsewhere {
        remote: remote.to_string(),
        branch,
        remote_commit,
        pull_request,
        containment: "patch_id",
        matching_commit: matching_commit.clone(),
    })
}

/// Head branch and commit of an open pull request, read with the trusted gh.
fn open_pull_request_head(main_root: &Path, number: u64) -> Result<(String, String), String> {
    let mut command = crate::operations::github_command();
    command
        .args([
            "pr",
            "view",
            &number.to_string(),
            "--json",
            "state,headRefName,headRefOid",
        ])
        .current_dir(main_root)
        .stdin(std::process::Stdio::null());
    let output =
        crate::bounded_output::output_within(&mut command, TRACKED_ELSEWHERE_REMOTE_BUDGET)
            .map_err(|error| format!("could not run gh pr view {number}: {error}"))?
            .ok_or_else(|| format!("gh pr view {number} did not answer in time"))?;
    if !output.status.success() {
        return Err(format!(
            "gh pr view {number} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("gh pr view {number} returned unreadable JSON: {error}"))?;
    if value.get("state").and_then(serde_json::Value::as_str) != Some("OPEN") {
        return Err(format!("pull request #{number} is not open"));
    }
    let branch = value
        .get("headRefName")
        .and_then(serde_json::Value::as_str)
        .filter(|branch| !branch.is_empty())
        .ok_or_else(|| format!("pull request #{number} reports no head branch"))?;
    let head = value
        .get("headRefOid")
        .and_then(serde_json::Value::as_str)
        .filter(|head| head.len() == 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| format!("pull request #{number} reports no head commit"))?;
    Ok((branch.to_string(), head.to_string()))
}
