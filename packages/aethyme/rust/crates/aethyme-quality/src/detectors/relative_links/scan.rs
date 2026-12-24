//! The repository scan.

use super::{
    DetectionMode, EXTENSIONS, RelativeLinksDetector, comment_mentions, inline_code_ranges,
    is_temp_path, markdown_destination_ranges, markdown_line_is_example, patterns,
};
use crate::model::{Finding, Severity};
use crate::util::{py_slice, py_strip};
use crate::walk::{py_suffix, read_file_safe, rglob_all, should_skip_file};
use std::path::Path;

impl RelativeLinksDetector {
    pub(super) fn detect_with_mode(&self, repo_path: &Path, mode: DetectionMode) -> Vec<Finding> {
        let mut findings = Vec::new();

        for entry in rglob_all(repo_path) {
            let suffix = py_suffix(&entry.path);
            if !entry.is_file || !EXTENSIONS.contains(&suffix.as_str()) {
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
            let inspect_markdown =
                mode == DetectionMode::QualityInspection && suffix.as_str() == ".md";
            let mut fence = None;

            for (line_num, line) in content.split('\n').enumerate() {
                let line_num = line_num + 1;
                if inspect_markdown && markdown_line_is_example(line, &mut fence) {
                    continue;
                }
                let destination_ranges = if inspect_markdown {
                    markdown_destination_ranges(line)
                } else {
                    Default::default()
                };
                let code_ranges = if inspect_markdown {
                    inline_code_ranges(line)
                } else {
                    Default::default()
                };

                for (pattern, path_type) in patterns() {
                    for matched_path in pattern.find_iter(line) {
                        if inspect_markdown
                            && (!destination_ranges.iter().any(|range| {
                                range.start <= matched_path.start()
                                    && matched_path.end() <= range.end
                            }) || code_ranges.iter().any(|range| {
                                range.start <= matched_path.start()
                                    && matched_path.end() <= range.end
                            }))
                        {
                            continue;
                        }
                        if mode == DetectionMode::QualityInspection
                            && is_temp_path(line, &matched_path)
                        {
                            continue;
                        }
                        let absolute_path = matched_path.as_str();
                        if !inspect_markdown && comment_mentions(line, absolute_path) {
                            continue;
                        }
                        findings.push(Finding {
                            detector: "relative-links".to_string(),
                            severity: Severity::Warning,
                            message: format!("Absolute {path_type} should use relative path"),
                            file_path: rel.clone(),
                            line_number: Some(line_num as i64),
                            evidence: Some(py_slice(py_strip(line), 150)),
                            suggestion: Some(
                                "Use relative paths for better portability across environments"
                                    .to_string(),
                            ),
                        });
                    }
                }
            }
        }

        findings
    }
}
