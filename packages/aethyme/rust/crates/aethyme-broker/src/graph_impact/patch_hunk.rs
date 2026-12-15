//! Hunk-header parsing for the unified-patch parser. Pure string functions.

use super::patch::LineRange;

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
