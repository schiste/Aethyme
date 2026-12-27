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

/// How many pull requests one lookup lists. `gh` lists 30 unless told, which
/// enough forks using our branch name could fill.
pub(super) const PULL_REQUEST_LOOKUP_LIMIT: usize = 100;

/// The open pull request of this repository whose head is exactly `branch`,
/// from `gh pr list` JSON.
///
/// `gh pr list --head` matches the branch name in every fork, so only an
/// explicit `isCrossRepository: false` makes a pull request ours, wherever it
/// stands in the list. `Ok(None)` is a proven absence, on which a caller may
/// open one. An answer that leaves it open is an error naming what is missing:
/// guessing either way would adopt a stranger's pull request or open a second
/// one beside ours.
pub(super) fn parse_pull_request_list(
    stdout: &str,
    branch: &str,
) -> Result<Option<SessionPullRequest>, String> {
    let value: serde_json::Value = serde_json::from_str(stdout.trim())
        .map_err(|error| format!("GitHub's pull request listing is not JSON ({error})"))?;
    let listed = value
        .as_array()
        .ok_or("GitHub's pull request listing is not a list")?;
    let on_branch = || {
        listed.iter().filter(|pr| {
            pr["headRefName"].as_str() == Some(branch)
                && pr["state"]
                    .as_str()
                    .is_some_and(|state| state.eq_ignore_ascii_case("open"))
        })
    };
    if let Some(pr) = on_branch().find(|pr| pr["isCrossRepository"].as_bool() == Some(false)) {
        return Ok(Some(SessionPullRequest {
            url: pr["url"].as_str().unwrap_or_default().to_string(),
            number: pr["number"].as_i64().unwrap_or_default(),
            state: pr["state"].as_str().unwrap_or_default().to_string(),
            created: false,
            ci_skips_drafts: false,
            draft: pr["isDraft"].as_bool().unwrap_or(false),
        }));
    }
    if let Some(pr) = on_branch().find(|pr| pr["isCrossRepository"].as_bool().is_none()) {
        return Err(format!(
            "GitHub did not say whether pull request #{} on {branch} comes from a fork",
            pr["number"].as_i64().unwrap_or_default()
        ));
    }
    if listed.len() >= PULL_REQUEST_LOOKUP_LIMIT {
        return Err(format!(
            "{} pull requests use the branch name {branch} and none of those listed is this \
             repository's; the list may be cut short",
            listed.len()
        ));
    }
    Ok(None)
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
    parse_pull_request_list(stdout, branch).map_err(|unknown| {
        BrokerOpError::InvalidCoordinatedOperation {
            reason: format!(
                "{unknown}; no pull request was adopted or opened. Run the same command again"
            ),
        }
    })
}
