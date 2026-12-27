//! Listing open pull requests through the GitHub CLI.

use super::*;

impl GithubCliRepositoryWatchProvider {
    pub(crate) fn list_with_deadline(
        repository: &str,
        limit: usize,
        deadline: std::time::Duration,
    ) -> Result<Vec<RepositoryPullRequest>, PullRequestWatchError> {
        let mut command = Command::new("gh");
        command.args([
            "pr",
            "list",
            "--repo",
            repository,
            "--state",
            "open",
            "--limit",
            &limit.to_string(),
            "--json",
            "number,title,author,url,headRefOid,isDraft",
        ]);
        inspect_repository_pr_list(&mut command, deadline, 4 * 1024 * 1024)
    }
}

pub(super) fn inspect_repository_pr_list(
    command: &mut Command,
    deadline: std::time::Duration,
    output_budget: usize,
) -> Result<Vec<RepositoryPullRequest>, PullRequestWatchError> {
    let output = match crate::bounded_output::output_limited(command, deadline, output_budget)? {
        crate::bounded_output::LimitedOutput::Completed(output) => output,
        crate::bounded_output::LimitedOutput::Deadline => {
            return Err(PullRequestWatchError::Provider(
                "repository PR observation exceeded its deadline".into(),
            ));
        }
        crate::bounded_output::LimitedOutput::OutputLimit => {
            return Err(PullRequestWatchError::Provider(
                "repository PR observation exceeded its output budget".into(),
            ));
        }
    };
    if !output.status.success() {
        return Err(PullRequestWatchError::Provider(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    parse_github_pr_list(&output.stdout)
}

pub(crate) fn parse_github_pr_list(
    raw: &[u8],
) -> Result<Vec<RepositoryPullRequest>, PullRequestWatchError> {
    let value: serde_json::Value = serde_json::from_slice(raw)?;
    let Some(items) = value.as_array() else {
        return Err(PullRequestWatchError::Provider(
            "gh pr list did not return an array".into(),
        ));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(number) = item.get("number").and_then(serde_json::Value::as_i64) else {
            return Err(PullRequestWatchError::Provider(
                "gh pr list returned a pull request without a number".into(),
            ));
        };
        out.push(RepositoryPullRequest {
            number,
            title: item
                .get("title")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            author: item
                .get("author")
                .and_then(|author| author.get("login"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            url: item
                .get("url")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            head_sha: item
                .get("headRefOid")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            is_draft: item
                .get("isDraft")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        });
    }
    Ok(out)
}
