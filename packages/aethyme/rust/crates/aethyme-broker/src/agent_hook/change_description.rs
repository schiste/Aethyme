//! Where another session is changing a file.

use super::*;

/// Where another session is changing a file, summarised for one note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PeerChange {
    /// "lines 40–88, 120" or a lease-only description.
    pub(super) where_: String,
    /// Function or section names Git reported for the changed hunks.
    pub(super) symbols: Vec<String>,
}

/// `claimed` is the explicit claim that put the session in the note, if any;
/// `diff` is the zero-context diff already read for `path`, if any.
pub(super) fn describe_change(
    other: &Session,
    path: &str,
    claimed: Option<&str>,
    diff: Option<&str>,
) -> PeerChange {
    let ranges = match diff {
        Some(diff) => parse_hunks(diff),
        None => other
            .diff_base
            .as_deref()
            .or(other.adoption_base.as_deref())
            .and_then(|base| {
                crate::GitRepo::at_known_root(std::path::Path::new(&other.worktree_path))
                    .working_zero_context_diff(base, path)
                    .ok()
            })
            .map(|diff| parse_hunks(&diff))
            .unwrap_or_default(),
    };
    if ranges.0.is_empty() {
        let where_ = match claimed {
            Some(claim) if claim != path => format!("`{claim}` (claimed)"),
            _ => "this file".to_string(),
        };
        return PeerChange {
            where_,
            symbols: Vec::new(),
        };
    }
    let (spans, symbols) = ranges;
    let text = format_spans(&spans);
    let noun = if spans.len() == 1 && spans[0].0 == spans[0].1 {
        "line"
    } else {
        "lines"
    };
    PeerChange {
        where_: format!("{noun} {text}"),
        // Git's default hunk context is "the previous line that starts with a
        // letter", which names a function in code and an arbitrary line in
        // prose or data. Only code gets symbol names.
        symbols: if is_code_path(path) {
            symbols
        } else {
            Vec::new()
        },
    }
}

/// Whether Git's hunk context for `path` is likely a function or section
/// name rather than an arbitrary preceding line.
pub(super) fn is_code_path(path: &str) -> bool {
    let extension = std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    !matches!(
        extension.as_str(),
        "" | "txt"
            | "md"
            | "json"
            | "yml"
            | "yaml"
            | "toml"
            | "lock"
            | "csv"
            | "snap"
            | "html"
            | "svg"
    )
}

/// New-side line spans and hunk function context from a `-U0` patch.
pub(super) fn parse_hunks(diff: &str) -> (Vec<(u32, u32)>, Vec<String>) {
    let mut spans = Vec::new();
    let mut symbols: Vec<String> = Vec::new();
    for line in diff.lines() {
        let Some(rest) = line.strip_prefix("@@ ") else {
            continue;
        };
        let Some(end) = rest.find(" @@") else {
            continue;
        };
        let header = &rest[..end];
        let context = rest[end + 3..].trim();
        if let Some(new) = header
            .split_whitespace()
            .find_map(|part| part.strip_prefix('+'))
        {
            let mut fields = new.splitn(2, ',');
            let start: u32 = fields.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let count: u32 = fields.next().and_then(|s| s.parse().ok()).unwrap_or(1);
            let start = start.max(1);
            let last = if count == 0 { start } else { start + count - 1 };
            spans.push((start, last));
        }
        if !context.is_empty() {
            let symbol: String = context.chars().take(48).collect();
            if !symbols.contains(&symbol) {
                symbols.push(symbol);
            }
        }
    }
    (spans, symbols)
}

/// "40–88, 120, 131–140" with adjacent spans merged and at most four shown.
pub(super) fn format_spans(spans: &[(u32, u32)]) -> String {
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for &(start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 + 1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    let shown: Vec<String> = merged
        .iter()
        .take(4)
        .map(|(start, end)| {
            if start == end {
                start.to_string()
            } else {
                format!("{start}–{end}")
            }
        })
        .collect();
    let more = merged.len().saturating_sub(4);
    if more > 0 {
        format!("{} (+{more} more)", shown.join(", "))
    } else {
        shown.join(", ")
    }
}
