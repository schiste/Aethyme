//! References in Markdown.

use super::*;

/// `](target)` links and backticked repository paths.
pub(in crate::import_map) fn extract_markdown(text: &str) -> Vec<RawRef> {
    let mut refs = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b']' if bytes.get(index + 1) == Some(&b'(') => {
                let start = index + 2;
                let end = bytes[start..]
                    .iter()
                    .position(|byte| matches!(byte, b')' | b' ' | b'\n' | b'"' | b'\''))
                    .map_or(bytes.len(), |offset| start + offset);
                if let Some(target) = text.get(start..end) {
                    let target = target.trim_matches(|c| c == '<' || c == '>');
                    if !is_external_link(target) {
                        push_ref(&mut refs, EdgeKind::DocLink, target, Vec::new());
                    }
                }
                index = end.max(index + 1);
            }
            b'`' if bytes.get(index + 1) != Some(&b'`') => {
                let start = index + 1;
                let end = bytes[start..]
                    .iter()
                    .position(|byte| matches!(byte, b'`' | b'\n'))
                    .map_or(bytes.len(), |offset| start + offset);
                if bytes.get(end) == Some(&b'`')
                    && let Some(span) = text.get(start..end)
                    && looks_like_repo_path(span)
                {
                    push_ref(&mut refs, EdgeKind::DocLink, span, Vec::new());
                }
                index = end + 1;
            }
            _ => index += 1,
        }
    }
    refs
}

fn is_external_link(target: &str) -> bool {
    target.is_empty()
        || target.starts_with('#')
        || target.contains("://")
        || target.starts_with("mailto:")
        || target.starts_with("tel:")
}

fn looks_like_repo_path(span: &str) -> bool {
    if span.len() > 200 || span.contains(char::is_whitespace) || span.contains("://") {
        return false;
    }
    let span = span.split(['#', ':']).next().unwrap_or(span);
    span.contains('/')
        && matches!(
            extension(span),
            "py" | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "mts"
                | "md"
                | "mdx"
                | "json"
                | "yml"
                | "yaml"
                | "toml"
                | "sh"
                | "rs"
                | "sql"
                | "css"
        )
}
