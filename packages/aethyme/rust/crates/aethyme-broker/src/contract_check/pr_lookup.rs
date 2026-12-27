//! Pull requests associated with a commit.

/// `(number, body)` for each pull request in a
/// `GET /repos/{owner}/{repo}/commits/{sha}/pulls` response.
pub fn associated_pull_requests(json: &str) -> Result<Vec<(u64, String)>, String> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| format!("unreadable GitHub response: {error}"))?;
    let pulls = value
        .as_array()
        .ok_or_else(|| "unexpected GitHub response: not a list of pull requests".to_string())?;
    Ok(pulls
        .iter()
        .filter_map(|pull| {
            let number = pull.get("number")?.as_u64()?;
            let body = pull
                .get("body")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            Some((number, body))
        })
        .collect())
}
