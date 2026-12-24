//! The policy switch, and recognising an existing issue.

use super::*;

pub(super) fn policy_allows_issue_sets(config: &str) -> Result<bool, String> {
    let value: toml::Value = config
        .parse()
        .map_err(|error| format!("target issue policy is invalid: {error}"))?;
    match value
        .get("issue_workflows")
        .and_then(|table| table.get("issue_sets"))
    {
        None => Ok(false),
        Some(value) if value.as_str() == Some("allow") => Ok(true),
        Some(value) if value.as_str() == Some("deny") => Ok(false),
        Some(_) => Err(format!(
            "{ISSUE_SETS_POLICY_KEY} must be \"allow\" or \"deny\""
        )),
    }
}

pub(super) fn marker_matches(issues: &[Value], marker: &str) -> Result<Vec<u64>, String> {
    let mut matches = Vec::new();
    for issue in issues {
        if issue.get("pull_request").is_some() {
            continue;
        }
        let number = issue
            .get("number")
            .and_then(Value::as_u64)
            .filter(|number| *number > 0)
            .ok_or("GitHub issue listing omitted a valid issue number")?;
        let body = match issue.get("body") {
            Some(Value::String(body)) => body.as_str(),
            Some(Value::Null) => "",
            _ => return Err("GitHub issue listing omitted a valid body".into()),
        };
        if body.contains(marker) {
            matches.push(number);
        }
    }
    Ok(matches)
}

pub(super) fn contains_database_id(issues: &[Value], expected: u64) -> Result<bool, String> {
    let mut found = false;
    for issue in issues {
        let id = issue
            .get("id")
            .and_then(Value::as_u64)
            .filter(|id| *id > 0)
            .ok_or("GitHub relationship listing omitted a valid issue ID")?;
        found |= id == expected;
    }
    Ok(found)
}
