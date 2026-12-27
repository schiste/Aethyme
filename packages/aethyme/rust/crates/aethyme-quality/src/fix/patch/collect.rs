//! Accepting patches.

use super::super::safety::{RiskLevel, SafetyEngine};
use super::{FilePatch, PatchGenerator};
use std::path::{Path, PathBuf};

/// `Path.relative_to`: purely lexical, `None` where Python raises
/// `ValueError`. A path equal to the base yields `.` (Python's
/// `PurePath('.')`), not the empty path.
pub(super) fn relative_to(path: &Path, base: &Path) -> Option<PathBuf> {
    let rel = path.strip_prefix(base).ok()?;
    if rel.as_os_str().is_empty() {
        Some(PathBuf::from("."))
    } else {
        Some(rel.to_path_buf())
    }
}

impl PatchGenerator {
    pub fn new(repo_path: &Path, safety_engine: SafetyEngine) -> Self {
        PatchGenerator {
            repo_path: repo_path.to_path_buf(),
            safety_engine,
            patches: Vec::new(),
        }
    }

    /// Port of `add_patch`. Returns the index of the stored patch, or
    /// `None` where the Python returns `None`: a path outside the repo,
    /// a no-op change, or a file the safety engine refuses.
    ///
    /// Relative paths start at the repository root. Absolute paths must
    /// be inside that root. The safety checks examine the full destination,
    /// including the checkout's ancestors. A checkout under a protected
    /// directory such as `build/` can therefore have zero accepted patches
    /// even when quality inspection reports findings.
    ///
    /// The low→medium escalation on an unsafe validation is preserved.
    /// Combined with the doubling check tripping on empty originals,
    /// that is why every newly created file lands as medium risk and so
    /// requires approval before `--apply` writes it.
    pub fn add_patch(
        &mut self,
        file_path: &Path,
        original_content: &str,
        new_content: &str,
        fix_type: &str,
    ) -> Option<usize> {
        let mut file_path = file_path.to_path_buf();
        if file_path.is_absolute() {
            match relative_to(&file_path, &self.repo_path) {
                Some(rel) => file_path = rel,
                None => return None, // Python: logs "File outside repo".
            }
        }

        if original_content == new_content {
            return None;
        }

        let full_path = self.repo_path.join(&file_path);
        let mut risk_level = match self.safety_engine.assess_risk(&full_path, fix_type) {
            Ok(level) => level,
            Err(_) => return None, // Python: logs "Cannot patch file".
        };

        let validation = self
            .safety_engine
            .validate_changes(original_content, new_content);
        if !validation.safe && risk_level == RiskLevel::Low {
            risk_level = RiskLevel::Medium;
        }

        let mut patch = FilePatch::new(
            file_path,
            original_content.to_string(),
            new_content.to_string(),
            fix_type.to_string(),
            risk_level,
        );
        patch.validation = Some(validation);
        self.patches.push(patch);
        Some(self.patches.len() - 1)
    }
}
