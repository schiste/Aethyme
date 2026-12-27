//! Redacting configuration and headers.

use super::redaction_urls::redact_userinfo;

/// Redact a Git `key=value` configuration assignment. The value goes when the
/// key can carry a credential: any `*extraheader` (`http.extraHeader`,
/// `http.<url>.extraHeader`), a `credential.*` setting, or a key naming an
/// authorization, cookie, token, secret or password. A URL loses its user
/// part on both sides: `url.https://x:SECRET@host/.insteadOf` holds it in the
/// key. The rest of the key survives so the journal still shows which setting
/// the command overrode.
pub(super) fn redact_config_assignment(assignment: &str) -> String {
    // Before the split: a password holding `=` would end the key early.
    let assignment = redact_userinfo(assignment);
    let Some((key, _value)) = assignment.split_once('=') else {
        return assignment;
    };
    let lowered = key.to_ascii_lowercase();
    let sensitive = [
        "extraheader",
        "authorization",
        "cookie",
        "credential",
        "token",
        "secret",
        "password",
    ]
    .iter()
    .any(|needle| lowered.contains(needle));
    if sensitive {
        format!("{key}=[REDACTED]")
    } else {
        assignment
    }
}

/// Headers whose value never carries a credential. Any other is hidden: a
/// list of the secret ones would miss `Cookie`, `X-Api-Key` and the next one.
const PLAIN_HEADERS: &[&str] = &[
    "accept",
    "accept-encoding",
    "accept-language",
    "content-length",
    "content-type",
    "if-match",
    "if-modified-since",
    "if-none-match",
    "user-agent",
    "x-github-api-version",
    "x-http-method-override",
];

/// Redact the value of a `gh api -H "Name: value"` header unless its name is
/// in [`PLAIN_HEADERS`]. The header name survives; text without a name does
/// not.
pub(super) fn redact_header(header: &str) -> String {
    let Some((name, _value)) = header.split_once(':') else {
        return "[REDACTED]".to_string();
    };
    if PLAIN_HEADERS.contains(&name.trim().to_ascii_lowercase().as_str()) {
        header.to_string()
    } else {
        format!("{name}: [REDACTED]")
    }
}

pub(in super::super) fn is_github_pull_request_merge(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("pr")
        && args.get(1).map(String::as_str) == Some("merge")
}
