//! What kind of directory a reconciliation found.

use super::*;

impl ReconciledDirectory {
    pub fn unclaimed(&self) -> bool {
        self.claim == DirectoryClaim::Unclaimed
    }

    /// How the directory should be described to someone deciding what to do
    /// with it. A former worktree and a stray directory want different
    /// handling, and the `.git` marker is the only evidence available without
    /// reading the contents.
    pub fn kind(&self) -> &'static str {
        if self.git_marker {
            "untracked_worktree"
        } else {
            "stray_directory"
        }
    }
}
