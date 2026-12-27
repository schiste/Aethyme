//! Substring tests used to shape a response.

// ── response synthesis ──────────────────────────────────────────────────

pub(in crate::explore) fn contains_any_text(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}
