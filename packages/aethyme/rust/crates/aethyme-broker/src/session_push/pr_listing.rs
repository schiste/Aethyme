//! Reading pull request listings and the files of the base branch.

use super::*;

/// What the base branch says about the pull request about to be opened: its
/// template, and whether its CI skips drafts. Read from the fetched default
/// branch because that is the commit GitHub takes both from, and read without
/// a checkout. Unreadable means "no template" and "no note": both only shape
/// text, and must never fail a push that already happened.
pub(super) struct BaseBranchFiles {
    pub(super) template: Option<String>,
    pub(super) ci_skips_drafts: bool,
}

impl BaseBranchFiles {
    pub(super) fn read(repo: &GitRepo, base: &str) -> Self {
        let paths = repo.tracked_files_at(base).unwrap_or_default();
        let read = |path: &str| repo.file_at_commit(base, path).ok().flatten();
        let template = crate::pr_body::template_path(&paths).and_then(read);
        let ci_skips_drafts = paths
            .iter()
            .filter(|path| {
                path.starts_with(".github/workflows/")
                    && (path.ends_with(".yml") || path.ends_with(".yaml"))
            })
            .filter_map(|path| read(path))
            .any(|workflow| crate::pr_body::workflow_skips_drafts(&workflow));
        Self {
            template,
            ci_skips_drafts,
        }
    }
}

/// The open pull request whose head is exactly `branch`, from `gh pr list`
/// JSON. Anything unparseable is "none found" -- creation then fails loudly
/// on the post-create lookup rather than trusting a guess.
pub(super) fn parse_pull_request_list(stdout: &str, branch: &str) -> Option<SessionPullRequest> {
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).ok()?;
    value.as_array()?.iter().find_map(|pr| {
        (pr["headRefName"].as_str() == Some(branch)
            && pr["state"]
                .as_str()
                .is_some_and(|state| state.eq_ignore_ascii_case("open")))
        .then(|| SessionPullRequest {
            url: pr["url"].as_str().unwrap_or_default().to_string(),
            number: pr["number"].as_i64().unwrap_or_default(),
            state: pr["state"].as_str().unwrap_or_default().to_string(),
            created: false,
            ci_skips_drafts: false,
            draft: pr["isDraft"].as_bool().unwrap_or(false),
        })
    })
}

pub(super) fn parse_complete_pull_request_list(
    stdout: &str,
    branch: &str,
    stdout_truncated: bool,
) -> Result<Option<SessionPullRequest>, BrokerOpError> {
    if stdout_truncated {
        return Err(BrokerOpError::InvalidCoordinatedOperation {
            reason: "GitHub pull request listing exceeded the broker capture limit; refusing to assume no matching pull request exists".into(),
        });
    }
    Ok(parse_pull_request_list(stdout, branch))
}
