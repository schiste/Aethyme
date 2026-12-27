//! Titles and bodies, bounded and cleaned.

use super::*;

/// Cut `text` to at most `max` bytes on a character boundary.
fn bounded(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max.saturating_sub("\n\n[truncated]".len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n\n[truncated]", &text[..end])
}

/// Redact and bound free text, and neutralize any marker it carries so a
/// body can never claim another fingerprint.
pub(super) fn clean(text: &str, max: usize) -> String {
    let redacted = redact_secrets(text).replace("<!--", "&lt;!--");
    bounded(&redacted, max)
}

pub fn issue_title(title: &str) -> String {
    let single_line = redact_secrets(title).replace(['\n', '\r'], " ");
    single_line.trim().chars().take(TITLE_MAX_CHARS).collect()
}

pub fn issue_body(fingerprint: &str, body: &str) -> String {
    format!(
        "{}\n\n---\n_Opened by `aethyme broker advanced issues upsert` for outcome `{fingerprint}`. \
         It is updated while the outcome keeps failing and closed when it recovers._\n\n{}\n",
        clean(body, BODY_MAX_BYTES),
        outcome_marker(fingerprint)
    )
}
