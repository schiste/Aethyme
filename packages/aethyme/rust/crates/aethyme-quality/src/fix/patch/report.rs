//! Summaries of the collected patches.

use super::super::safety::RiskLevel;
use super::{GeneratorSummary, PatchGenerator};
use std::path::PathBuf;

impl PatchGenerator {
    pub fn get_summary(&self) -> GeneratorSummary {
        let mut low = 0i64;
        let mut medium = 0i64;
        let mut high = 0i64;
        let mut by_fix_type: Vec<(String, i64)> = Vec::new();
        for patch in &self.patches {
            match patch.risk_level {
                RiskLevel::Low => low += 1,
                RiskLevel::Medium => medium += 1,
                RiskLevel::High => high += 1,
            }
            match by_fix_type.iter_mut().find(|(k, _)| *k == patch.fix_type) {
                Some((_, count)) => *count += 1,
                None => by_fix_type.push((patch.fix_type.clone(), 1)),
            }
        }
        GeneratorSummary {
            total_files: self.patches.len() as i64,
            total_low_risk: low,
            total_medium_risk: medium,
            total_high_risk: high,
            by_fix_type,
            requires_approval: medium + high,
        }
    }

    pub fn create_commit_message(&self) -> String {
        let summary = self.get_summary();
        let mut lines = vec!["fix: apply autofixes".to_string(), String::new()];
        for (fix_type, count) in &summary.by_fix_type {
            lines.push(format!("- {fix_type}: {count} files"));
        }
        lines.push(String::new());
        lines.push(format!("Total files modified: {}", summary.total_files));
        lines.push(format!(
            "Risk levels: {} low, {} medium, {} high",
            summary.total_low_risk, summary.total_medium_risk, summary.total_high_risk
        ));
        lines.push(String::new());
        lines.push("Generated with Aethyme Autofixer".to_string());
        lines.join("\n")
    }

    pub fn get_changed_files(&self) -> Vec<PathBuf> {
        self.patches
            .iter()
            .map(|patch| self.repo_path.join(&patch.file_path))
            .collect()
    }
}
