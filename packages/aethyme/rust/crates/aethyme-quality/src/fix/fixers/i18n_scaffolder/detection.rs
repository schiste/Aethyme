//! Telling user-facing text from code.

use super::{CODE_INDICATORS, I18nScaffolder};

/// CPython `str.islower()`: at least one cased character, and no cased
/// character is upper- or titlecase.
pub(super) fn py_islower(text: &str) -> bool {
    let mut has_cased = false;
    for c in text.chars() {
        if c.is_uppercase() {
            return false;
        }
        if c.is_lowercase() {
            has_cased = true;
        }
    }
    has_cased
}

impl I18nScaffolder {
    pub(super) fn has_i18n(&self, content: &str) -> bool {
        self.i18n_patterns.iter().any(|p| p.is_match(content))
    }

    /// Port of `_is_likely_code`.
    pub(super) fn is_likely_code(&self, text: &str) -> bool {
        let len = text.chars().count();
        if !(3..=100).contains(&len) {
            return true;
        }
        if CODE_INDICATORS
            .iter()
            .any(|indicator| text.contains(indicator))
        {
            return true;
        }
        if py_islower(text) && !text.contains(' ') {
            return true;
        }
        if self.camel_start.is_match(text) || text.contains('_') {
            return true;
        }
        false
    }
}
