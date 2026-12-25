//! A merge, rebase or similar left in progress.

use super::*;

/// A Git operation a worktree is part-way through, and whether its index
/// still holds unresolved conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InProgressOperation {
    /// `merge`, `rebase`, `cherry-pick` or `revert`; `None` when only the
    /// index records unmerged entries (a conflicted `stash pop`, say).
    pub operation: Option<&'static str>,
    pub unresolved_conflicts: bool,
}

impl InProgressOperation {
    /// "session 7 is mid-merge with unresolved conflicts", and the like.
    pub fn describe(self, session_id: i64) -> String {
        match (self.operation, self.unresolved_conflicts) {
            (Some(operation), true) => {
                format!("session {session_id} is mid-{operation} with unresolved conflicts")
            }
            (Some(operation), false) => format!("session {session_id} is mid-{operation}"),
            (None, _) => format!("session {session_id} has unresolved conflicts"),
        }
    }
}

/// The operation `worktree` is in the middle of, read from its Git directory
/// without running Git, so `status` can check every session without forking.
pub fn worktree_operation_in_progress(worktree: &Path) -> Option<&'static str> {
    let git_dir = worktree_git_dir(worktree)?;
    [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ]
    .into_iter()
    .find(|(marker, _)| git_dir.join(marker).exists())
    .map(|(_, operation)| operation)
}

impl GitRepo {
    /// The first Git operation left in progress in this checkout, or a held
    /// index lock: a merge, cherry-pick, revert, bisect or rebase that a
    /// person or agent is in the middle of. Paths resolve through
    /// `rev-parse --git-path`, so linked worktrees and relocated git
    /// directories are checked where Git itself keeps them.
    pub fn in_progress_operation(&self) -> Result<Option<&'static str>, GitError> {
        const MARKERS: [(&str, &str); 7] = [
            ("MERGE_HEAD", "a merge is in progress"),
            ("CHERRY_PICK_HEAD", "a cherry-pick is in progress"),
            ("REVERT_HEAD", "a revert is in progress"),
            ("BISECT_LOG", "a bisect is in progress"),
            ("rebase-merge", "a rebase is in progress"),
            ("rebase-apply", "a rebase or am is in progress"),
            ("index.lock", "another Git process holds the index lock"),
        ];
        let mut args = vec!["rev-parse"];
        for (marker, _) in MARKERS {
            args.extend(["--git-path", marker]);
        }
        let output = run_git(&self.root, &args)?;
        let paths: Vec<&str> = output.lines().collect();
        if paths.len() != MARKERS.len() {
            return Err(GitError::Git {
                args: "rev-parse --git-path".into(),
                stderr: format!(
                    "expected {} paths, Git printed {}",
                    MARKERS.len(),
                    paths.len()
                ),
            });
        }
        for ((_, reason), path) in MARKERS.iter().zip(paths) {
            if self.root.join(path).exists() {
                return Ok(Some(reason));
            }
        }
        Ok(None)
    }

    /// Untracked paths from porcelain status. Used for the adoption-time
    /// foreign-file snapshot; keeping the status grammar here prevents
    /// output decoration from becoming "foreign" broker state.
    /// A commit holding this checkout's tracked working content for `paths`
    /// on top of HEAD, or `None` when none of them differs from HEAD.
    ///
    /// Nothing is stashed and no ref moves. The content is staged into a
    /// private copy of the index, because every index-writing command --
    /// `git stash create` included, even under `GIT_OPTIONAL_LOCKS=0` --
    /// refreshes the checkout's real index, and the broker reads that
    /// file's mtime as evidence the session's agent is working. Classifying
    /// another session's edits must not make an idle session look active.
    /// Whether this checkout is part-way through a merge, rebase,
    /// cherry-pick or revert, or holds unmerged index entries. Building a
    /// tree from such an index fails, so callers check this first.
    pub fn operation_in_progress(&self) -> Result<Option<InProgressOperation>, GitError> {
        let operation = worktree_operation_in_progress(&self.root);
        let unresolved_conflicts = !run_git(&self.root, &["ls-files", "--unmerged"])?
            .trim()
            .is_empty();
        Ok(
            (operation.is_some() || unresolved_conflicts).then_some(InProgressOperation {
                operation,
                unresolved_conflicts,
            }),
        )
    }
}
