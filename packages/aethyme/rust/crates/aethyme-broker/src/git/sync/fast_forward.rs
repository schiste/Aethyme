//! Advancing a checkout without losing local changes.

use super::*;

impl GitRepo {
    /// Fast-forward the checked-out branch and worktree to an exact commit.
    /// The caller is responsible for clean-worktree and ancestry preflight;
    /// `--ff-only` keeps Git as the final enforcement boundary.
    pub fn fast_forward_checkout(&self, commit: &str) -> Result<(), GitError> {
        run_git(&self.root, &["merge", "--ff-only", commit])?;
        Ok(())
    }

    /// Fast-forward the checked-out `branch` from exactly `from` to `to`.
    ///
    /// The branch ref moves by compare-and-swap, so a HEAD that moved after
    /// the caller's preflight fails here instead of being carried forward.
    /// The index and worktree then follow with a two-tree `read-tree -m -u`,
    /// which refuses on any local change or a held index lock; in that case
    /// the ref is swapped back so the checkout is left exactly as found.
    pub fn fast_forward_checkout_from(
        &self,
        branch: &str,
        from: &str,
        to: &str,
    ) -> Result<(), GitError> {
        let reference = format!("refs/heads/{branch}");
        run_git(&self.root, &["update-ref", &reference, to, from])?;
        if let Err(error) = run_git(&self.root, &["read-tree", "-m", "-u", from, to]) {
            let restored = run_git(&self.root, &["update-ref", &reference, from, to]);
            if let Err(restore) = restored {
                return Err(GitError::Git {
                    args: format!("read-tree -m -u {from} {to}"),
                    stderr: format!(
                        "{error}; restoring {reference} to {from} also failed: {restore}"
                    ),
                });
            }
            return Err(error);
        }
        Ok(())
    }

    /// Move the index and working tree from `from` to `to`, leaving every
    /// unrelated local change where it is. The first half of a primary
    /// checkout fast-forward; the branch ref moves only afterwards
    /// ([`Self::swap_branch_ref`]), so an interruption between the two leaves
    /// the tree ahead of HEAD, never HEAD ahead of the tree.
    ///
    /// A two-tree `read-tree -m -u` is Git's own branch-switch rule: a path
    /// whose content is the same in `from` and `to` keeps its index entry and
    /// working file untouched; a path the update changes is replaced only when
    /// its index entry and working file still match `from`; an untracked or
    /// ignored file the update would write over makes Git refuse. On refusal
    /// nothing is written. No stash, reset, forced checkout or submodule update.
    ///
    /// Runs under its own `budget`, not an enclosing command deadline. No
    /// repository hook runs: `read-tree` and `update-index` have none.
    pub(crate) fn update_tree_preserving_local_changes(
        &self,
        from: &str,
        to: &str,
        budget: Duration,
    ) -> Result<(), GitError> {
        let hooks_off = format!("core.hooksPath={NO_HOOKS_PATH}");
        // Refresh only the stat data of entries whose content is unchanged,
        // so a file touched without being edited is not taken for a local
        // change. It never rewrites an entry whose content differs. Best
        // effort: `read-tree` stays the arbiter when this cannot run.
        run_git_own_bound(
            &self.root,
            &["-c", &hooks_off, "update-index", "-q", "--refresh"],
            budget,
        )
        .ok();
        run_git_own_bound(
            &self.root,
            &["-c", &hooks_off, "read-tree", "-m", "-u", from, to],
            budget,
        )?;
        Ok(())
    }

    /// Commits after `from` up to `to` along `to`'s first-parent line, oldest
    /// first, each a descendant of `from` (so a fast-forward target).
    pub(crate) fn fast_forward_steps(&self, from: &str, to: &str) -> Result<Vec<String>, GitError> {
        let range = format!("{from}..{to}");
        let listing = run_git(
            &self.root,
            &[
                "rev-list",
                "--reverse",
                "--first-parent",
                "--ancestry-path",
                &range,
            ],
        )?;
        Ok(listing
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect())
    }
}
