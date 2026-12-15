//! Header-line helpers for the unified-patch parser: path extraction and
//! hunk-header parsing. Pure string functions with no I/O.

use super::patch::LineRange;

/// Strip surrounding quotes and a trailing tab-separated timestamp or
/// annotation from a `---`/`+++` path, then drop a `a/`/`b/` prefix.
/// `/dev/null` is `None`.
pub(super) fn header_path(raw: &str) -> Option<String> {
    let raw = raw.split('\t').next().unwrap_or(raw).trim();
    let raw = raw
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(raw);
    if raw == "/dev/null" || raw.is_empty() {
        return None;
    }
    let stripped = raw
        .strip_prefix("a/")
        .or_else(|| raw.strip_prefix("b/"))
        .unwrap_or(raw);
    Some(stripped.to_string())
}

/// Best-effort `(old, new)` paths from a `diff --git a/x b/y` line. The
/// `---`/`+++`/`rename` lines that follow are authoritative; this only
/// supplies a fallback for mode-only or binary changes.
pub(super) fn git_header_paths(rest: &str) -> (Option<String>, Option<String>) {
    let midpoint = rest.len() / 2;
    if rest.len() % 2 == 1
        && rest.as_bytes()[midpoint] == b' '
        && let (Some(old), Some(new)) = (
            header_path(&rest[..midpoint]),
            header_path(&rest[midpoint + 1..]),
        )
        && old == new
    {
        return (Some(old), Some(new));
    }
    match rest.rfind(" b/") {
        Some(split) => (header_path(&rest[..split]), header_path(&rest[split + 1..])),
        None => (None, None),
    }
}

/// Parse `@@ -a[,b] +c[,d] @@` into `((a, b), (c, d))`; an omitted count is 1.
pub(super) fn hunk_counts(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let body = line.strip_prefix("@@ -")?;
    let (old, rest) = body.split_once(" +")?;
    let (new, _) = rest.split_once(" @@").or_else(|| rest.split_once(" "))?;
    Some((span(old)?, span(new)?))
}

fn span(text: &str) -> Option<(u32, u32)> {
    match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

/// Inclusive line range a hunk side touches. An empty side (pure insertion on
/// the old side, pure deletion on the new side) marks the boundary between
/// line `start` and `start + 1` as touched; line 0 clamps to line 1.
pub(super) fn side_range(start: u32, count: u32) -> LineRange {
    if count == 0 {
        LineRange {
            start: start.max(1),
            end: start.saturating_add(1),
        }
    } else {
        LineRange {
            start,
            end: start.saturating_add(count - 1),
        }
    }
}
