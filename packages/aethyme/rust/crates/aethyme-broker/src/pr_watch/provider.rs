//! Reading a pull request through `gh` within a deadline.

use super::*;

impl GithubCliPullRequestWatchProvider {
    pub(crate) fn inspect_with_deadline(
        request: &PullRequestWatchRequest,
        deadline: std::time::Duration,
    ) -> Result<PullRequestSnapshot, PullRequestWatchError> {
        // `createdAt` and `mergedAt` are requested for `broker advanced
        // insights`, not for the snapshot: they are the provider's own record
        // of when the pull request opened and merged, and no amount of polling
        // can recover either one after the fact — the first poll is already too
        // late to observe the opening, and a merged pull request reports
        // `MERGED` on every poll thereafter.
        let fields = "number,title,url,state,baseRefName,baseRefOid,headRefName,headRefOid,isDraft,mergeStateStatus,comments,reviews,statusCheckRollup,createdAt,mergedAt";
        let mut command = Command::new("gh");
        command.args([
            "pr",
            "view",
            &request.pr_number.to_string(),
            "--repo",
            &request.repository,
            "--json",
            fields,
        ]);
        let output =
            match crate::bounded_output::output_limited(&mut command, deadline, 4 * 1024 * 1024)? {
                crate::bounded_output::LimitedOutput::Completed(output) => output,
                crate::bounded_output::LimitedOutput::Deadline => {
                    let reason = if deadline == std::time::Duration::from_secs(3) {
                        "PR observation exceeded its three-second deadline".to_string()
                    } else {
                        format!(
                            "PR observation exceeded its {}ms deadline",
                            deadline.as_millis()
                        )
                    };
                    return Err(PullRequestWatchError::Provider(reason));
                }
                crate::bounded_output::LimitedOutput::OutputLimit => {
                    return Err(PullRequestWatchError::Provider(
                        "PR observation exceeded its output budget".into(),
                    ));
                }
            };
        if !output.status.success() {
            return Err(PullRequestWatchError::Provider(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        parse_github_snapshot(&output.stdout, &request.event_kinds)
    }
}

pub(crate) fn activity_digest(snapshot: &PullRequestSnapshot) -> String {
    let mut activities = snapshot.activities.clone();
    activities.sort_by(|a, b| {
        (a.kind, &a.provider_id, &a.updated_at).cmp(&(b.kind, &b.provider_id, &b.updated_at))
    });
    let bytes = serde_json::to_vec(&(
        &snapshot.head_sha,
        &snapshot.state,
        &snapshot.is_draft,
        activities,
    ))
    .expect("serializable pull request activity metadata");
    format!("{:x}", Sha256::digest(bytes))
}
