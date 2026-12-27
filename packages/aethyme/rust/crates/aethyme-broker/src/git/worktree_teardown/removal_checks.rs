//! What refuses a removal.

use super::*;

impl GitRepo {
    /// Every removal of a checkout passes here: a path a running `broker
    /// start` has reserved (`crate::start_reservation`) is refused with the
    /// recorded reason `start_in_progress`, whichever lane asked.
    pub(super) fn refuse_if_start_in_progress(&self, worktree: &Path) -> Result<(), GitError> {
        let Ok(main_root) = self.main_root() else {
            return Ok(());
        };
        crate::start_reservation::refuse_if_start_in_progress(&main_root, worktree).map_err(
            |reason| GitError::Git {
                args: format!("worktree remove {}", worktree.display()),
                stderr: reason,
            },
        )
    }

    /// Every local branch as `(name, tip)`, sorted by name (`refs/heads/`
    /// stripped).
    pub(crate) fn for_each_local_branch(&self) -> Result<Vec<(String, String)>, GitError> {
        let listing = run_git(
            &self.root,
            &[
                "for-each-ref",
                "--sort=refname",
                "--format=%(objectname) %(refname)",
                "refs/heads/",
            ],
        )?;
        Ok(listing
            .lines()
            .filter_map(|line| line.split_once(' '))
            .filter_map(|(tip, reference)| {
                Some((
                    reference.strip_prefix("refs/heads/")?.to_string(),
                    tip.to_string(),
                ))
            })
            .collect())
    }
}
