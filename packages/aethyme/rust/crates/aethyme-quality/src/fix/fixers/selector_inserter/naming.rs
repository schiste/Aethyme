//! Selector names.

use super::SelectorInserter;
use std::path::Path;

/// `re.sub(r"(?<!^)(?=[A-Z])", "-", name).lower()` — a zero-width
/// insertion before every ASCII uppercase letter except at position
/// zero. The `regex` crate has no lookaround, so this is done directly.
pub(super) fn kebab_from_camel(name: &str) -> String {
    let mut out = String::with_capacity(name.len() * 2);
    for (index, c) in name.char_indices() {
        if index > 0 && c.is_ascii_uppercase() {
            out.push('-');
        }
        out.push(c);
    }
    out.to_lowercase()
}

impl SelectorInserter {
    /// Port of `_generate_selector_name`.
    ///
    /// Returns `None` where the Python raises `IndexError`: an
    /// attribute whose captured value is whitespace-only makes
    /// `value.split()[0]` index an empty list. That propagates out of
    /// `fix` and `process_file` skips the file entirely.
    pub(super) fn generate_selector_name(
        &self,
        element_name: &str,
        attributes: &str,
        file_path: &Path,
    ) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        let component_name = file_path
            .file_stem()
            .map(|stem| stem.to_string_lossy())
            .unwrap_or_default();
        if !component_name.is_empty() && component_name != "index" {
            parts.push(kebab_from_camel(&component_name));
        }

        let base_element = element_name
            .rsplit('.')
            .next()
            .unwrap_or(element_name)
            .to_lowercase();
        parts.push(base_element);

        for pattern in &self.attr_patterns {
            let Some(caps) = pattern.captures(attributes) else {
                continue;
            };
            let raw = caps.get(1).unwrap().as_str();
            // `value.split()[0]` — IndexError on whitespace-only.
            let first = raw.split_whitespace().next()?;
            let value = first.replace("btn-", "").replace("button-", "");
            if !value.is_empty() && !parts.contains(&value) {
                parts.push(value);
            }
            break;
        }

        if parts.len() == 1 {
            parts.push("element".to_string());
        }
        Some(parts[..parts.len().min(3)].join("-"))
    }
}
