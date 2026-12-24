//! One proposed file rewrite.

use super::super::safety::RiskLevel;
use super::{FilePatch, PatchSummary, contained};
use crate::nofollow;
use std::path::{Path, PathBuf};

impl FilePatch {
    pub fn new(
        file_path: PathBuf,
        original_content: String,
        new_content: String,
        fix_type: String,
        risk_level: RiskLevel,
    ) -> Self {
        FilePatch {
            file_path,
            original_content,
            new_content,
            fix_type,
            risk_level,
            validation: None,
        }
    }

    /// Unified diff (3 lines of context) from `a/<path>` to `b/<path>`;
    /// empty when the content is unchanged.
    pub fn generate_diff(&self) -> String {
        let name = self.file_path.display();
        similar::udiff::unified_diff(
            similar::Algorithm::Myers,
            &self.original_content,
            &self.new_content,
            3,
            Some((&format!("a/{name}"), &format!("b/{name}"))),
        )
    }

    pub fn get_summary(&self) -> PatchSummary {
        let orig_lines = self.original_content.lines().count() as i64;
        let new_lines = self.new_content.lines().count() as i64;
        PatchSummary {
            file: self.file_path.display().to_string(),
            fix_type: self.fix_type.clone(),
            risk_level: self.risk_level,
            lines_added: new_lines - orig_lines,
            size_change: self.new_content.chars().count() as i64
                - self.original_content.chars().count() as i64,
            has_changes: self.original_content != self.new_content,
        }
    }

    /// Port of `apply`: write `new_content` to `repo_path / file_path`
    /// (or to `file_path` itself when it is absolute, or when no repo
    /// root was supplied). Returns false on any write failure — the
    /// Python swallows the exception the same way, which is what makes
    /// a "partial" apply status reachable.
    ///
    /// A symlink as the last component is refused. With `repo_path`, so is
    /// any path, relative or absolute, whose resolved parent is outside it.
    ///
    /// No parent directory is created: the Python `open(..., "w")` does
    /// not, and every fixer proposes files in directories it already
    /// walked.
    ///
    /// The write only happens while the file still holds the content the
    /// patch was computed from (or is still absent, for a created file);
    /// a file that already holds the new content counts as applied.
    /// Every fixer reads the tree before any patch is written, so a second
    /// patch to the same file would otherwise silently discard the first;
    /// it fails instead and is reported.
    pub fn apply(&self, repo_path: Option<&Path>) -> bool {
        let Some(target) = contained::resolve(repo_path, &self.file_path) else {
            return false;
        };
        let current = match nofollow::read(&target) {
            Ok(current) => current,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return false,
        };
        if current == self.new_content {
            // Already applied: re-applying is a no-op, not a conflict.
            return true;
        }
        if current != self.original_content {
            return false;
        }
        nofollow::write(&target, &self.new_content).is_ok()
    }
}
