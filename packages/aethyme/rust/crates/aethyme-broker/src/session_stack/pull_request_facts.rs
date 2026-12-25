//! Parsing the provider's pull-request facts.

use super::*;

/// Parse `gh pr list|view --json number,state,headRefName,headRefOid,
/// baseRefName,mergeCommit` output: one object or an array of them.
pub(crate) fn parse_pull_request_facts(stdout: &str) -> Result<Vec<PullRequestFact>, String> {
    let value: Value = serde_json::from_str(stdout.trim())
        .map_err(|error| format!("unreadable pull request JSON: {error}"))?;
    let items = match value {
        Value::Array(items) => items,
        object @ Value::Object(_) => vec![object],
        _ => return Err("pull request JSON is neither an object nor an array".into()),
    };
    items
        .iter()
        .map(|item| {
            let text = |field: &str| item[field].as_str().unwrap_or_default().to_string();
            let number = item["number"]
                .as_i64()
                .filter(|number| *number > 0)
                .ok_or_else(|| "a pull request has no number".to_string())?;
            let state = match item["state"]
                .as_str()
                .map(str::to_ascii_uppercase)
                .as_deref()
            {
                Some("OPEN") => PullRequestState::Open,
                Some("MERGED") => PullRequestState::Merged,
                Some("CLOSED") => PullRequestState::Closed,
                other => return Err(format!("pull request #{number} has state {other:?}")),
            };
            let head_oid = text("headRefOid").to_ascii_lowercase();
            if head_oid.len() != 40 || !head_oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(format!("pull request #{number} has no full head commit"));
            }
            Ok(PullRequestFact {
                number,
                state,
                head_branch: text("headRefName"),
                head_oid,
                base_branch: text("baseRefName"),
                merge_commit: item["mergeCommit"]["oid"]
                    .as_str()
                    .filter(|oid| !oid.is_empty())
                    .map(str::to_ascii_lowercase),
                cross_repository: item["isCrossRepository"].as_bool().unwrap_or(true),
            })
        })
        .collect()
}
