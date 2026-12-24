//! Redacting configuration and headers.

use super::*;

/// Redact the value of a Git `key=value` configuration assignment whose key
/// can carry a credential: any `*extraheader` (`http.extraHeader`,
/// `http.<url>.extraHeader`), or a key naming an authorization, token, or
/// password. The key survives so the journal still shows which setting the
/// command overrode.
pub(super) fn redact_config_assignment(assignment: &str) -> String {
    let Some((key, _value)) = assignment.split_once('=') else {
        return assignment.to_string();
    };
    let lowered = key.to_ascii_lowercase();
    let sensitive = ["extraheader", "authorization", "token", "password"]
        .iter()
        .any(|needle| lowered.contains(needle));
    if sensitive {
        format!("{key}=[REDACTED]")
    } else {
        assignment.to_string()
    }
}

/// Redact the value of a `gh api -H "Name: value"` header that can carry a
/// credential: `Authorization`, `Proxy-Authorization`, or any header whose
/// name contains `token`. The header name survives.
pub(super) fn redact_header(header: &str) -> String {
    let Some((name, _value)) = header.split_once(':') else {
        return header.to_string();
    };
    let lowered = name.trim().to_ascii_lowercase();
    let sensitive =
        lowered == "authorization" || lowered == "proxy-authorization" || lowered.contains("token");
    if sensitive {
        format!("{name}: [REDACTED]")
    } else {
        header.to_string()
    }
}

pub(in super::super) fn is_github_pull_request_merge(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("pr")
        && args.get(1).map(String::as_str) == Some("merge")
}
