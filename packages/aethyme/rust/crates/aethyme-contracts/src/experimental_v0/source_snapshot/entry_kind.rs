//! Entry kinds and their Git modes.

use super::*;

impl EntryKind {
    /// The Git mode string that encodes this kind in the manifest.
    pub fn git_mode(self) -> &'static str {
        match self {
            Self::Regular => "100644",
            Self::Executable => "100755",
            Self::Symlink => "120000",
        }
    }

    /// Parse a Git mode string as printed by `git ls-tree`. Submodules
    /// (`160000`), trees and anything else are refused explicitly: v0 cannot
    /// identify their content, and silently skipping them would misreport a
    /// partial snapshot as complete.
    pub fn from_git_mode(mode: &str) -> Result<Self, SourceSnapshotError> {
        match mode {
            "100644" => Ok(Self::Regular),
            "100755" => Ok(Self::Executable),
            "120000" => Ok(Self::Symlink),
            other => Err(SourceSnapshotError::UnsupportedMode {
                mode: other.to_string(),
            }),
        }
    }
}
