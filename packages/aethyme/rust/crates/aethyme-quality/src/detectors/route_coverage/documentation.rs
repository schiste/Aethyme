//! Docstring checks around each route.

use super::{RouteCoverageDetector, RouteDefinition};
use crate::model::{Finding, Severity};
use crate::walk::read_file_safe;
use std::path::Path;

impl RouteCoverageDetector {
    pub(super) fn check_route_documentation(
        &self,
        repo_path: &Path,
        routes: &[RouteDefinition],
    ) -> Vec<Finding> {
        let mut findings = Vec::new();

        for route in routes {
            // Python re-read the file per route.
            let Some(content) = read_file_safe(&route.file) else {
                continue;
            };
            if content.is_empty() {
                continue;
            }
            let lines: Vec<&str> = content.split('\n').collect();
            let line_num = route.line; // 1-based

            let has_marker =
                |s: &str| s.contains("\"\"\"") || s.contains("'''") || s.contains("/**");

            // Look at the 10 lines up to and INCLUDING the decorator
            // line (Python's range(max(0, line_num-10), line_num) over
            // 0-based indices).
            let start = line_num.saturating_sub(10);
            let mut has_docs = (start..line_num).any(|i| {
                let line = lines.get(i).copied().unwrap_or("");
                has_marker(line)
            });

            // Then the up-to-5 lines after the decorator, but only when
            // line_num < len(lines) - 1 (off-by-one kept as-is).
            if !has_docs && line_num + 1 < lines.len() {
                let end = (line_num + 5).min(lines.len());
                let next_content = lines[line_num..end].join("\n");
                if has_marker(&next_content) {
                    has_docs = true;
                }
            }

            if !has_docs {
                let rel = route
                    .file
                    .strip_prefix(repo_path)
                    .unwrap_or(&route.file)
                    .to_string_lossy()
                    .to_string();
                findings.push(Finding {
                    detector: "route-coverage".to_string(),
                    severity: Severity::Warning,
                    message: format!("Undocumented API route: {} {}", route.method, route.path),
                    file_path: rel,
                    line_number: Some(line_num as i64),
                    evidence: None,
                    suggestion: Some(
                        "Add docstring/JSDoc describing the endpoint, parameters, and responses"
                            .to_string(),
                    ),
                });
            }
        }

        findings
    }
}
