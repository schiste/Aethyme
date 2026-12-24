//! Python's notions of whitespace and stripping.

use super::*;

/// Python `str.isspace()`-compatible whitespace test. `char::is_whitespace`
/// covers the Unicode White_Space property (incl. U+0085); Python's
/// `isspace` additionally treats the ASCII separator controls as space.
pub(in crate::hygiene) fn py_isspace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

pub(in crate::hygiene) fn py_strip(s: &str) -> &str {
    s.trim_matches(py_isspace)
}

pub(in crate::hygiene) fn py_rstrip(s: &str) -> &str {
    s.trim_end_matches(py_isspace)
}
