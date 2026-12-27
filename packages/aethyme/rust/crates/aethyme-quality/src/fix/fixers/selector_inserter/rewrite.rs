//! Inserting selectors into JSX and Vue markup.

use super::{INTERACTIVE_ELEMENTS, SelectorInserter};
use std::path::Path;

impl SelectorInserter {
    /// Port of `_fix_jsx`. Returns `None` where the Python raises
    /// (see `generate_selector_name`), which `process_file` swallows
    /// into "no fix for this file".
    pub(super) fn fix_jsx(&self, content: &str, file_path: &Path) -> Option<(String, bool)> {
        let mut new_content = content.to_string();
        let mut changes_made = false;
        for caps in self.jsx_element.captures_iter(content) {
            let element_name = caps.get(1).unwrap().as_str();
            let attributes = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            let closing = caps.get(3).unwrap().as_str();
            let base_element = element_name.rsplit('.').next().unwrap_or(element_name);
            if !INTERACTIVE_ELEMENTS.contains(&base_element) {
                continue;
            }
            if attributes.contains("data-ui=") || attributes.contains("data-testid=") {
                continue;
            }

            let selector_name = self.generate_selector_name(element_name, attributes, file_path)?;
            let prefix = if attributes.is_empty() {
                " ".to_string()
            } else {
                format!("{} ", attributes.trim_end_matches(char::is_whitespace))
            };
            let old_element = caps.get(0).unwrap().as_str();
            let new_element =
                format!("<{element_name}{prefix}data-ui=\"{selector_name}\"{closing}");
            // Replace only the FIRST remaining occurrence, so repeated
            // identical elements are each rewritten in turn.
            new_content = new_content.replacen(old_element, &new_element, 1);
            changes_made = true;
        }
        Some((new_content, changes_made))
    }

    /// Port of `_fix_vue`: only the first `<template>` block is
    /// considered, and the rewritten block replaces EVERY occurrence of
    /// the original block text.
    pub(super) fn fix_vue(&self, content: &str, file_path: &Path) -> Option<(String, bool)> {
        let Some(caps) = self.vue_template.captures(content) else {
            return Some((content.to_string(), false));
        };
        let template_content = caps.get(1).unwrap().as_str();
        let (new_template, changed) = self.fix_jsx(template_content, file_path)?;
        if changed {
            Some((content.replace(template_content, &new_template), true))
        } else {
            Some((content.to_string(), false))
        }
    }
}
