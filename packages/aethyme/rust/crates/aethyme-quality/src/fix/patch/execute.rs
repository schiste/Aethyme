//! Previewing, applying and saving.

use super::super::safety::RiskLevel;
use super::{ApplyOutcome, FilePatch, GeneratorSummary, PatchGenerator, PatchSummary};
use std::path::{Path, PathBuf};

impl PatchGenerator {
    /// Every patch's unified diff, concatenated (each already ends in a
    /// newline, so the result is one multi-file patch).
    pub fn generate_unified_diff(&self) -> String {
        self.patches
            .iter()
            .map(|patch| patch.generate_diff())
            .collect()
    }

    /// Port of `dry_run` — the diff and per-patch summaries, nothing
    /// written.
    pub fn dry_run(&self) -> (GeneratorSummary, String, Vec<PatchSummary>) {
        (
            self.get_summary(),
            self.generate_unified_diff(),
            self.patches.iter().map(FilePatch::get_summary).collect(),
        )
    }

    /// Port of `apply`. The approval gate is evaluated BEFORE any file
    /// is touched: if any patch is medium or high risk and approval was
    /// not explicitly skipped, nothing at all is written.
    pub fn apply(&self, skip_approval: bool) -> ApplyOutcome {
        if !skip_approval {
            let requires_approval: Vec<&FilePatch> = self
                .patches
                .iter()
                .filter(|patch| matches!(patch.risk_level, RiskLevel::Medium | RiskLevel::High))
                .collect();
            if !requires_approval.is_empty() {
                return ApplyOutcome::RequiresApproval {
                    message: format!("{} patches require approval", requires_approval.len()),
                    patches: requires_approval
                        .into_iter()
                        .map(FilePatch::get_summary)
                        .collect(),
                };
            }
        }

        let mut applied: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        for patch in &self.patches {
            let name = patch.file_path.display().to_string();
            if patch.apply(Some(&self.repo_path)) {
                applied.push(name);
            } else {
                failed.push(name);
            }
        }

        ApplyOutcome::Executed {
            status: if failed.is_empty() {
                "success"
            } else {
                "partial"
            },
            applied,
            failed,
        }
    }

    pub fn save_patch_file(&self, output_path: &Path) -> std::io::Result<PathBuf> {
        std::fs::write(output_path, self.generate_unified_diff())?;
        Ok(output_path.to_path_buf())
    }
}
