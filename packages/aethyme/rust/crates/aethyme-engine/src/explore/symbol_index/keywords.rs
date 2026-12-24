//! Refreshing the last-use time of a cache file.

use super::*;

const DEFINITION_MODIFIERS: &[&str] = &[
    "pub",
    "export",
    "default",
    "async",
    "static",
    "public",
    "private",
    "protected",
    "abstract",
    "final",
    "override",
    "internal",
    "open",
    "unsafe",
    "extern",
    "declare",
    "readonly",
    "sealed",
    "inline",
    "virtual",
    "data",
    "partial",
];

fn keyword_kind(word: &str) -> Option<&'static str> {
    Some(match word {
        "fn" | "def" | "function" | "func" | "fun" | "sub" => "function",
        "class" | "object" | "record" => "class",
        "struct" | "union" => "struct",
        "enum" => "enum",
        "trait" | "protocol" => "trait",
        "interface" => "interface",
        "type" | "typedef" => "type",
        "const" => "variable",
        "module" | "mod" | "namespace" => "module",
        "macro_rules!" => "macro",
        "impl" | "extension" => "impl",
        _ => return None,
    })
}

/// Language-agnostic "this line introduces a named definition" check:
/// optional modifiers (`pub(crate)`, `export default`, `async`), a
/// definition keyword, then the defined name. Returns `(kind, name)`.
pub(in crate::explore) fn line_definition(line: &str) -> Option<(&'static str, &str)> {
    let mut rest = line.trim_start();
    for _ in 0..6 {
        let end = rest
            .find(|ch: char| ch.is_whitespace() || ch == '(')
            .unwrap_or(rest.len());
        let word = &rest[..end];
        if let Some(kind) = keyword_kind(word) {
            let mut after = rest[end..].trim_start();
            if word == "func" && after.starts_with('(') {
                // Go method receiver: `func (s *Server) Name(`.
                after = after[after.find(')')? + 1..].trim_start();
            }
            let after = after.trim_start_matches(['*', '&']);
            let name_end = after
                .find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '$'))
                .unwrap_or(after.len());
            let name = &after[..name_end];
            return (!name.is_empty()).then_some((kind, name));
        }
        if !DEFINITION_MODIFIERS.contains(&word) {
            return None;
        }
        let mut next = &rest[end..];
        if next.starts_with('(') {
            // `pub(crate)`
            next = &next[next.find(')')? + 1..];
        }
        rest = next.trim_start();
    }
    None
}

/// Keyword-introduced definitions for any language, including the ones no
/// parser covers and declarations a parser skips.
pub(super) fn keyword_definitions(content: &str) -> Vec<Definition> {
    content
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let (kind, name) = line_definition(line)?;
            (kind != "impl").then(|| Definition {
                name: name.to_string(),
                kind: kind.into(),
                start_line: index as u32 + 1,
                end_line: index as u32 + 1,
            })
        })
        .collect()
}
