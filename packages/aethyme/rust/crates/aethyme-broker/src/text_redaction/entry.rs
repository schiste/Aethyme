//! Redacting secrets from a message.

use super::*;

/// Remove credentials from `text`: URL user-info is replaced in place, and
/// the text is cut at the earliest remaining secret marker.
pub(crate) fn redact_secrets(text: &str) -> String {
    let mut redacted = redact_url_userinfo(text);
    if let Some(index) = earliest_secret(&redacted) {
        redacted.truncate(index);
        redacted.push_str(REDACTED);
    }
    redacted
}

/// A failure message fit for durable local storage: secrets removed, then
/// capped at `max_chars` characters on a character boundary.
pub(crate) fn failure_message(text: &str, max_chars: usize) -> Option<String> {
    let redacted = redact_secrets(text.trim());
    if redacted.is_empty() {
        return None;
    }
    if redacted.chars().count() <= max_chars {
        return Some(redacted);
    }
    let mut capped: String = redacted.chars().take(max_chars).collect();
    capped.push('…');
    Some(capped)
}
