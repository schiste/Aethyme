//! Allowlisted `gh api` writes.

use super::*;

pub(super) fn is_plain_label(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// The [`SAFE_WRITE_ENDPOINTS`] entry `path` matches exactly for
/// `repository`, if any.
fn safe_write_endpoint(
    path: &str,
    repository: &str,
) -> Option<&'static (&'static [&'static str], &'static [&'static str])> {
    let rest = path
        .strip_prefix("repos/")?
        .strip_prefix(repository)?
        .strip_prefix('/')?;
    let segments: Vec<&str> = rest.split('/').collect();
    SAFE_WRITE_ENDPOINTS.iter().find(|(pattern, _)| {
        pattern.len() == segments.len()
            && pattern
                .iter()
                .zip(&segments)
                .all(|(want, got)| match *want {
                    "N" => is_number(got),
                    "L" => is_plain_label(got),
                    literal => literal == *got,
                })
    })
}

/// An exact allowlisted write: `-X <METHOD>` once, one endpoint, plain
/// `-f`/`-F key=value` fields (no `@file`), and optional output filters.
pub(super) fn is_safe_write(tokens: &[&str], repository: &str) -> bool {
    let mut method = None;
    let mut endpoint = None;
    let mut fields = Vec::new();
    let mut iter = tokens.iter();
    while let Some(&token) = iter.next() {
        match token {
            "-X" if method.is_none() => method = iter.next().copied(),
            "-f" | "-F" => match iter.next() {
                Some(field) => fields.push((token, *field)),
                None => return false,
            },
            "--silent" => {}
            "-q" | "--jq" => {
                if iter.next().is_none() {
                    return false;
                }
            }
            _ if !token.starts_with('-') && endpoint.is_none() => endpoint = Some(token),
            _ => return false,
        }
    }
    let (Some(method), Some(endpoint)) = (method, endpoint) else {
        return false;
    };
    let Some((pattern, methods)) = safe_write_endpoint(endpoint, repository) else {
        return false;
    };
    if !methods.contains(&method) {
        return false;
    }
    // Sub-issue mutations carry exactly one numeric database ID. Do not allow
    // arbitrary request fields or replace_parent, which can move a child.
    if *pattern == ["issues", "N", "sub_issues"] || *pattern == ["issues", "N", "sub_issue"] {
        return matches!(fields.as_slice(), [("-F", field)]
            if field.strip_prefix("sub_issue_id=")
                .and_then(|value| value.parse::<u64>().ok())
                .is_some_and(|id| id > 0));
    }
    if (*pattern == ["issues", "N", "dependencies", "blocked_by"]
        || *pattern == ["issues", "N", "dependencies", "blocked_by", "N"])
        && endpoint
            .split('/')
            .nth(4)
            .and_then(|value| value.parse::<u64>().ok())
            .is_none_or(|number| number == 0)
    {
        return false;
    }
    if *pattern == ["issues", "N", "dependencies", "blocked_by"] {
        return matches!(fields.as_slice(), [("-F", field)]
            if field.strip_prefix("issue_id=")
                .and_then(|value| value.parse::<u64>().ok())
                .is_some_and(|id| id > 0));
    }
    if *pattern == ["issues", "N", "dependencies", "blocked_by", "N"] {
        return fields.is_empty()
            && endpoint
                .rsplit('/')
                .next()
                .and_then(|value| value.parse::<u64>().ok())
                .is_some_and(|id| id > 0);
    }
    let issue_patch = *pattern == ["issues", "N"];
    fields.iter().all(|(flag, field)| {
        let Some((key, value)) = field.split_once('=') else {
            return false;
        };
        let plain_key = !key.is_empty()
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'[' | b']'));
        // `-F key=@file` reads a file the broker cannot see.
        let plain_value = !(*flag == "-F" && value.starts_with('@'));
        plain_key && plain_value && (!issue_patch || ISSUE_PATCH_FIELDS.contains(&key))
    })
}
