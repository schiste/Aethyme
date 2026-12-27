//! Finding and reading existing issues.

use super::*;

/// Find the open issue for this fingerprint: the journaled number first
/// (search indexes lag a fresh issue), then a marker search. Only an issue
/// whose body holds the exact marker counts.
pub(super) fn find_open(
    gh: &mut dyn OutcomeIssueGh,
    request: &OutcomeIssueRequest,
    known: Option<u64>,
) -> Result<Option<IssueRef>, OutcomeIssueError> {
    let marker = outcome_marker(&request.fingerprint);
    if let Some(number) = known
        && let Some(issue) = gh
            .view(&request.repository, number)
            .map_err(OutcomeIssueError::Gh)?
        && issue.open
        && issue.body.contains(&marker)
    {
        return Ok(Some(issue));
    }
    let found = gh
        .search_open(&request.repository, &marker)
        .map_err(OutcomeIssueError::Gh)?;
    Ok(found
        .into_iter()
        .filter(|issue| issue.open && issue.body.contains(&marker))
        .min_by_key(|issue| issue.number))
}

/// Run `gh` and return stdout, or the trimmed stderr as the error.
pub(super) fn gh_read(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("gh")
        .args(args)
        .output()
        .map_err(|error| format!("cannot run gh: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(super) fn parse_issue(value: &serde_json::Value) -> Option<IssueRef> {
    Some(IssueRef {
        number: value.get("number")?.as_u64()?,
        url: value.get("url")?.as_str()?.to_string(),
        open: value.get("state")?.as_str()?.eq_ignore_ascii_case("open"),
        body: value
            .get("body")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}

/// The issue number at the end of a `gh issue create` URL.
pub fn issue_number_from_url(stdout: &str) -> Option<(u64, String)> {
    let url = stdout
        .lines()
        .map(str::trim)
        .rfind(|line| line.starts_with("https://"))?;
    let number = url.rsplit('/').next()?.parse().ok()?;
    Some((number, url.to_string()))
}
