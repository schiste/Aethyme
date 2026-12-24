//! Pydantic model checks.

use super::{SchemaDriftDetector, glob_name_matches, patterns};
use crate::model::{Finding, Severity};
use crate::walk::{read_file_safe, rglob_all, should_skip_file};
use std::path::Path;

impl SchemaDriftDetector {
    /// Port of `_check_pydantic_models` — the exact state machine,
    /// including its quirks: a model immediately followed by another
    /// `class ...(BaseModel):` line never emits (the new class line
    /// takes the first branch), and a model still open at EOF never
    /// emits (no flush after the loop).
    pub(super) fn check_pydantic_models(&self, repo_path: &Path) -> Vec<Finding> {
        let patterns = patterns();
        let mut findings = Vec::new();

        for entry in rglob_all(repo_path) {
            // Python iterated rglob('*.py'): an fnmatch NAME filter
            // (no is_file gate). A directory named `x.py` would have
            // crashed the Python detector (IsADirectoryError escapes
            // read_file_safe's except tuple → engine error field); here
            // the read failure degrades to a skip — accepted divergence
            // for that pathological case.
            if !glob_name_matches(&entry.path, ".py") {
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

            let mut in_model = false;
            let mut model_name = String::new();
            let mut model_line = 0usize;
            let mut has_fields = false;
            let mut has_validators = false;

            for (line_num, line) in content.split('\n').enumerate() {
                let line_num = line_num + 1;
                if patterns.class_line.is_match(line) {
                    in_model = true;
                    let Some(caps) = patterns.class_name.captures(line) else {
                        in_model = false;
                        continue;
                    };
                    model_name = caps
                        .get(1)
                        .map(|m| m.as_str().to_string())
                        .unwrap_or_default();
                    model_line = line_num;
                    has_fields = false;
                    has_validators = false;
                } else if in_model {
                    if patterns.non_indented.is_match(line) {
                        if has_fields && !has_validators {
                            findings.push(Finding {
                                detector: "schema-drift".to_string(),
                                severity: Severity::Info,
                                message: format!("Pydantic model '{model_name}' has no validators"),
                                file_path: rel.clone(),
                                line_number: Some(model_line as i64),
                                evidence: None,
                                suggestion: Some(
                                    "Consider adding validators for data validation".to_string(),
                                ),
                            });
                        }
                        in_model = false;
                    }
                    // These still run in the same iteration even after
                    // in_model flips false (sequential ifs in Python).
                    if patterns.field_line.is_match(line) {
                        has_fields = true;
                    }
                    if patterns.validator.is_match(line) {
                        has_validators = true;
                    }
                }
            }
        }

        findings
    }
}
