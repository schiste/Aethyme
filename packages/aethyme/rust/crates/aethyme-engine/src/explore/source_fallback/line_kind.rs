//! Line references in results.

use super::*;

pub(super) fn is_definition_line(line: &str) -> bool {
    symbol_index::line_definition(line).is_some()
}

/// A line that imports or includes another module in a widely used syntax.
pub(super) fn is_import_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    [
        "import ", "from ", "use ", "#include", "#import", "using ", "require ", "require(",
    ]
    .iter()
    .any(|prefix| trimmed.starts_with(prefix))
        || (trimmed.starts_with("export ") && trimmed.contains(" from "))
}

/// A line that is only a comment in a widely used comment syntax (`//`,
/// `/*`, `*`, `#`, `--`, `;`, `<!--`, docstring quotes). `#` followed by a
/// word or `[` is a preprocessor directive or an attribute, not a comment.
pub(super) fn is_comment_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix('#') {
        return !rest.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '[');
    }
    ["//", "/*", "*", "--", ";", "<!--", "\"\"\"", "'''"]
        .iter()
        .any(|marker| trimmed.starts_with(marker))
}

// ── ranking ─────────────────────────────────────────────────────────────

pub(super) fn mask_weight(mask: u32, idf: &[f64]) -> f64 {
    idf.iter()
        .enumerate()
        .filter(|(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, weight)| weight)
        .sum()
}
