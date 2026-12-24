//! TypeScript interface checks.

use super::{SchemaDriftDetector, glob_name_matches, patterns};
use crate::model::{Finding, Severity};
use crate::util::py_strip;
use crate::walk::{read_file_safe, rglob_all, should_skip_file};
use std::path::Path;

impl SchemaDriftDetector {
    /// Port of `_check_typescript_interfaces`, including the
    /// `content[:content.find(line)]` quirk: the "is there an
    /// interface above?" check slices at the FIRST occurrence of the
    /// line's text (empty lines slice at 0), not at the line's actual
    /// position.
    pub(super) fn check_typescript_interfaces(&self, repo_path: &Path) -> Vec<Finding> {
        let patterns = patterns();
        let mut findings = Vec::new();

        for entry in rglob_all(repo_path) {
            if !glob_name_matches(&entry.path, ".ts") {
                continue;
            }
            if should_skip_file(&entry.path) {
                continue;
            }
            let Some(content) = read_file_safe(&entry.path) else {
                continue;
            };
            if content.is_empty() {
                continue;
            }

            let rel = entry
                .path
                .strip_prefix(repo_path)
                .unwrap_or(&entry.path)
                .to_string_lossy()
                .to_string();

            for (line_num, line) in content.split('\n').enumerate() {
                let line_num = line_num + 1;
                if patterns.any_type.is_match(line) {
                    let prefix_end = content.find(line).unwrap_or(0);
                    if content[..prefix_end].contains("interface") {
                        findings.push(Finding {
                            detector: "schema-drift".to_string(),
                            severity: Severity::Warning,
                            message: "Using 'any' type reduces type safety".to_string(),
                            file_path: rel.clone(),
                            line_number: Some(line_num as i64),
                            evidence: Some(py_strip(line).to_string()),
                            suggestion: Some(
                                "Replace 'any' with specific type or 'unknown'".to_string(),
                            ),
                        });
                    }
                }
            }
        }

        findings
    }
}
