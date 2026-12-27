//! Risk assessment and change validation.

use super::{RiskLevel, SafetyEngine, ValidationResult, ValidationStats};
use std::path::Path;

impl SafetyEngine {
    /// Port of `assess_risk`. Returns `Err` where the Python raises
    /// `ValueError` (generated file), which `PatchGenerator` turns into
    /// a dropped patch.
    ///
    /// The risk patterns are matched against the FULL path as posix,
    /// not the repo-relative one — so a repository living under a
    /// directory named e.g. `api` escalates every file to medium. That
    /// is the shipped behavior; parity first.
    pub fn assess_risk(&self, file_path: &Path, fix_type: &str) -> Result<RiskLevel, String> {
        let file_str = file_path.to_string_lossy();

        if self.detector.is_generated(file_path) {
            return Err(format!(
                "Cannot modify generated file: {}",
                file_path.display()
            ));
        }
        if self.high_risk.iter().any(|p| p.is_match(&file_str)) {
            return Ok(RiskLevel::High);
        }
        if self.medium_risk.iter().any(|p| p.is_match(&file_str)) {
            return Ok(RiskLevel::Medium);
        }

        Ok(match fix_type {
            "docs_regen" => RiskLevel::Low,
            "link_fix" => RiskLevel::Low,
            "selector_insert" => RiskLevel::Medium,
            "i18n_scaffold" => RiskLevel::Medium,
            "format_fix" => RiskLevel::Low,
            _ => RiskLevel::Medium,
        })
    }

    /// Port of `validate_changes`.
    ///
    /// Two quirks are load-bearing and preserved: the doubling check is
    /// `len(new) > len(original) * 2`, so ANY non-empty content written
    /// over an empty original trips it (this is what makes every newly
    /// created `FOLDER.md` escalate from low to medium); and the
    /// "reduced X" warnings are informational only — they never clear
    /// `safe`.
    pub fn validate_changes(&self, original_content: &str, new_content: &str) -> ValidationResult {
        let orig_lines = original_content.lines().count() as i64;
        let new_lines = new_content.lines().count() as i64;
        let orig_len = original_content.chars().count() as i64;
        let new_len = new_content.chars().count() as i64;

        let mut result = ValidationResult {
            safe: true,
            warnings: Vec::new(),
            stats: ValidationStats {
                original_lines: orig_lines,
                new_lines,
                lines_added: new_lines - orig_lines,
                size_change_bytes: new_len - orig_len,
            },
        };

        if new_len > orig_len * 2 {
            result
                .warnings
                .push("File size doubled - review recommended".to_string());
            result.safe = false;
        }
        if new_lines == 0 && orig_lines > 0 {
            result
                .warnings
                .push("All content removed - blocking change".to_string());
            result.safe = false;
        }

        for (pattern, name) in &self.important_patterns {
            let orig_count = pattern.find_iter(original_content).count();
            let new_count = pattern.find_iter(new_content).count();
            if orig_count > new_count {
                result
                    .warnings
                    .push(format!("Reduced {name} from {orig_count} to {new_count}"));
            }
        }

        result
    }

    pub fn get_approval_required(&self, risk_level: RiskLevel) -> bool {
        matches!(risk_level, RiskLevel::Medium | RiskLevel::High)
    }
}
