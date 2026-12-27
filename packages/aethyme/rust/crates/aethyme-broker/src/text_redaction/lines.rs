//! Opaque lines, separators and URL credentials.

use super::*;

/// The start of a line that is only a long run of base64, after any diff prefix.
pub(super) fn opaque_line(text: &str) -> Option<usize> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end();
        let content = body.strip_prefix(['+', '-', ' ']).unwrap_or(body).trim();
        let needed = if content.contains('/') {
            OPAQUE_LINE_WITH_SLASH_CHARS
        } else {
            OPAQUE_LINE_CHARS
        };
        if content.len() >= needed
            && content
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
            && content.chars().any(|c| c.is_ascii_uppercase())
            && content.chars().any(|c| c.is_ascii_lowercase())
            && content.chars().any(|c| c.is_ascii_digit())
        {
            return Some(offset + line.find(content).unwrap_or(0));
        }
        offset += line.len();
    }
    None
}

/// Remove whitespace and invisible formatting for conservative marker
/// detection, keeping case, while retaining each normalized byte's position in the original
/// text, so redaction can cut at the beginning of a split marker.
pub(super) fn compact_marker_separators(text: &str) -> (String, Vec<usize>) {
    let mut compact = String::with_capacity(text.len());
    let mut source_offsets = Vec::with_capacity(text.len());
    for (byte_offset, character) in text.char_indices() {
        if is_marker_separator(character) {
            continue;
        }
        compact.push(character);
        source_offsets.extend(std::iter::repeat_n(byte_offset, character.len_utf8()));
    }
    (compact, source_offsets)
}

/// `https://user:token@host/...` keeps its host and path; the user-info goes.
pub(super) fn redact_url_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(scheme_end) = rest.find("://") {
        let authority_start = scheme_end + 3;
        out.push_str(&rest[..authority_start]);
        let after = &rest[authority_start..];
        let authority_len = after
            .find(|c: char| c == '/' || c.is_whitespace() || matches!(c, '"' | '\'' | '>'))
            .unwrap_or(after.len());
        let authority = &after[..authority_len];
        match authority.rfind('@') {
            Some(at) => {
                out.push_str(REDACTED);
                out.push_str(&authority[at..]);
            }
            None => out.push_str(authority),
        }
        rest = &after[authority_len..];
    }
    out.push_str(rest);
    out
}
