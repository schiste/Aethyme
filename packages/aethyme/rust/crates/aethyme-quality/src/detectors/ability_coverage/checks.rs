//! Permission checks around protected routes.

use super::{AbilityCoverageDetector, ProtectedRoute, patterns};
use crate::model::{Finding, Severity};
use crate::util::py_slice;
use crate::walk::{any_entry_named, read_file_safe};
use std::path::Path;

impl AbilityCoverageDetector {
    pub(super) fn check_permission_definitions(
        &self,
        repo_path: &Path,
        routes: &[ProtectedRoute],
    ) -> Vec<Finding> {
        let patterns = patterns();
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

            // Window: 0-based indices [line_num-5, line_num+15) — 4
            // lines above through 14 below, decorator line included.
            let start = line_num.saturating_sub(5);
            let end = (line_num + 15).min(lines.len());
            let has_permission = (start..end).any(|i| {
                let line = lines.get(i).copied().unwrap_or("");
                patterns.permission.iter().any(|p| p.is_match(line))
            });

            if !has_permission {
                let rel = route
                    .file
                    .strip_prefix(repo_path)
                    .unwrap_or(&route.file)
                    .to_string_lossy()
                    .to_string();
                findings.push(Finding {
                    detector: "ability-coverage".to_string(),
                    severity: Severity::Warning,
                    message: "Protected route missing explicit permission check".to_string(),
                    file_path: rel,
                    line_number: Some(line_num as i64),
                    evidence: Some(py_slice(&route.content, 100)),
                    suggestion: Some(
                        "Add explicit permission check, e.g., check_permission('resource:action')"
                            .to_string(),
                    ),
                });
            }
        }

        findings
    }

    /// Port of `_check_authorization_checks`: pure existence globs
    /// (`**/abilities.py` etc.) with NO skip filter — a match under
    /// node_modules or .git counts, exactly like the Python glob.
    pub(super) fn check_authorization_checks(&self, repo_path: &Path) -> Vec<Finding> {
        let any_ability_file = any_entry_named(repo_path, "abilities.py")
            || any_entry_named(repo_path, "permissions.py")
            || any_entry_named(repo_path, "authorization.py");
        if any_ability_file {
            return Vec::new();
        }
        vec![Finding {
            detector: "ability-coverage".to_string(),
            severity: Severity::Info,
            message: "No centralized permission/ability definitions found".to_string(),
            file_path: ".".to_string(),
            line_number: None,
            evidence: None,
            suggestion: Some(
                "Create abilities.py or permissions.py to centralize authorization logic"
                    .to_string(),
            ),
        }]
    }
}
