//! The reporting surface.

use super::I18nScaffolder;
use crate::fix::fixers::base::Fixer;
use crate::util::py_strip;
use crate::walk;

impl I18nScaffolder {
    /// Port of `find_hardcoded_strings` (reporting surface; the CLI
    /// does not use it). Entries are `(file, line, text, kind)`.
    pub fn find_hardcoded_strings(&self) -> Vec<(String, i64, String, &'static str)> {
        let mut hardcoded = Vec::new();
        for entry in walk::rglob_all(&self.repo_path) {
            if !self.can_fix(&entry.path) {
                continue;
            }
            let Some(content) = walk::read_file_safe(&entry.path) else {
                continue;
            };
            if self.has_i18n(&content) {
                continue;
            }
            let rel = entry
                .path
                .strip_prefix(&self.repo_path)
                .unwrap_or(&entry.path);
            let rel = rel.display().to_string();
            for (regex, kind) in [(&self.jsx_text, "jsx_text"), (&self.string_literal, "prop")] {
                for caps in regex.captures_iter(&content) {
                    let text = py_strip(caps.get(1).unwrap().as_str());
                    if self.is_likely_code(text) {
                        continue;
                    }
                    let start = caps.get(0).unwrap().start();
                    let line = content[..start].matches('\n').count() as i64 + 1;
                    hardcoded.push((rel.clone(), line, text.to_string(), kind));
                }
            }
        }
        hardcoded
    }
}
