//! Ancestry that reports failure, and the first parent.

use super::*;

impl GitRepo {
    /// The checked form distinguishes "not an ancestor" from an inspection
    /// that failed or exhausted its enclosing deadline. Interactive status
    /// must not turn the latter into a divergence verdict.
    pub fn is_ancestor_checked(&self, ancestor: &str, descendant: &str) -> Result<bool, GitError> {
        let program = ProgramRead { root: &self.root };
        crate::git_read::answer(
            &self.root,
            ReadKind::IsAncestor,
            |git| git.is_ancestor(ancestor, descendant),
            || program.is_ancestor(ancestor, descendant),
        )
    }

    /// First parent of a commit, used to recover the exact promoted delta
    /// even though promotion details intentionally keep a compact payload.
    pub fn first_parent(&self, commit: &str) -> Result<String, GitError> {
        run_git(&self.root, &["rev-parse", &format!("{commit}^1")])
    }
}
