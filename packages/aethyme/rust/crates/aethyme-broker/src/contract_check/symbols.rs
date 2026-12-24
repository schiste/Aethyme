//! The tracked symbols of the consumers document.

use super::*;

/// Pull every backtick-wrapped symbol out of the consumers doc.
///
/// The doc uses `code` for everything that has cross-process blast
/// radius: file paths, CLI subcommand names, intent names, schema field
/// names, env vars. The whole set is tracked.
pub fn extract_tracked_symbols(doc_text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for token in inline_code_tokens(doc_text) {
        let token = token.trim();
        if token.len() < MIN_SYMBOL_LEN {
            continue;
        }
        if is_excluded(token) {
            continue;
        }
        out.insert(token.to_string());
    }
    out
}

/// Scan for `` `content` `` spans, mirroring the original regex
/// `` `([^`\n]+)` `` : content is one-or-more non-backtick characters and
/// cannot span a newline. A stray backtick that finds no partner is
/// skipped, and the next backtick may open a span (regex backtracking
/// semantics — `` ``x`` `` yields `x`).
pub(super) fn inline_code_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let chars: Vec<char> = line.chars().collect();
        let mut index = 0;
        while index < chars.len() {
            if chars[index] == '`' {
                let mut end = index + 1;
                while end < chars.len() && chars[end] != '`' {
                    end += 1;
                }
                if end < chars.len() && end > index + 1 {
                    out.push(chars[index + 1..end].iter().collect());
                    index = end + 1;
                    continue;
                }
            }
            index += 1;
        }
    }
    out
}

/// Symbols too generic to track usefully: bare ALLCAPS like `TODO`, bare
/// numbers, and bare JSON/Rust literals. The doc writes values such as
/// `true` or `null` when describing a field, but as tracked symbols they match
/// every removed boolean in the repository.
fn is_excluded(token: &str) -> bool {
    if token.chars().all(|c| c.is_ascii_uppercase()) {
        return true;
    }
    if matches!(token, "true" | "false" | "null" | "none" | "None" | "Some") {
        return true;
    }
    token.chars().all(|c| c.is_ascii_digit())
}
