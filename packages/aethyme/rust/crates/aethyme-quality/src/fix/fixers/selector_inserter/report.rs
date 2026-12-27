//! The reporting surface.

use super::{INTERACTIVE_ELEMENTS, SelectorInserter};
use crate::fix::fixers::base::Fixer;
use crate::walk;

impl SelectorInserter {
    /// Port of `find_missing_selectors` (the reporting surface; the CLI
    /// does not use it).
    pub fn find_missing_selectors(&self) -> Vec<(String, i64, String)> {
        let mut missing = Vec::new();
        for entry in walk::rglob_all(&self.repo_path) {
            if !self.can_fix(&entry.path) {
                continue;
            }
            let Some(content) = walk::read_file_safe(&entry.path) else {
                continue;
            };
            for caps in self.jsx_element.captures_iter(&content) {
                let element_name = caps.get(1).unwrap().as_str();
                let attributes = caps.get(2).map(|m| m.as_str()).unwrap_or("");
                let base_element = element_name.rsplit('.').next().unwrap_or(element_name);
                if !INTERACTIVE_ELEMENTS.contains(&base_element) {
                    continue;
                }
                if attributes.contains("data-ui=") || attributes.contains("data-testid=") {
                    continue;
                }
                let start = caps.get(0).unwrap().start();
                let line = content[..start].matches('\n').count() as i64 + 1;
                let rel = entry
                    .path
                    .strip_prefix(&self.repo_path)
                    .unwrap_or(&entry.path);
                missing.push((rel.display().to_string(), line, element_name.to_string()));
            }
        }
        missing
    }
}
