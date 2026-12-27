//! Redacting credentials inside URLs and API endpoints.

/// Query parameters whose value says which page or ref is asked for.
const PLAIN_PARAMETERS: &[&str] = &[
    "base",
    "branch",
    "direction",
    "environment",
    "event",
    "filter",
    "head",
    "labels",
    "page",
    "path",
    "per_page",
    "ref",
    "sha",
    "sort",
    "state",
    "status",
];

/// `text` with the user part of every URL hidden: `https://x:SECRET@host`.
/// The conventional `git@` is a login name and stays.
pub(super) fn redact_userinfo(text: &str) -> String {
    let mut parts = text.split("://");
    let mut redacted = parts.next().unwrap_or_default().to_string();
    for part in parts {
        redacted.push_str("://");
        // Not cut at the first `/`: an unescaped one can be in the password.
        match part.rsplit_once('@') {
            Some((user, host)) if user != "git" => {
                redacted.push_str("[REDACTED]@");
                redacted.push_str(host);
            }
            _ => redacted.push_str(part),
        }
    }
    redacted
}

/// `endpoint` with the value of every query parameter hidden unless its name
/// is known to be harmless. The path and the names stay readable.
pub(super) fn redact_query(endpoint: &str) -> String {
    let Some((path, query)) = endpoint.split_once('?') else {
        return endpoint.to_string();
    };
    let query = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((name, _)) if PLAIN_PARAMETERS.contains(&name) => pair.to_string(),
            Some((name, _)) => format!("{name}=[REDACTED]"),
            None => "[REDACTED]".to_string(),
        })
        .collect::<Vec<_>>()
        .join("&");
    format!("{path}?{query}")
}
