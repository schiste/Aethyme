//! Creating and reattaching session branches.

use super::*;

impl GitRepo {
    /// Attach the conventional broker branch to a JJ-created colocated Git
    /// worktree. This remains a local write in the fresh, reserved checkout.
    pub(crate) fn create_branch_at(&self, branch: &str, revision: &str) -> Result<(), GitError> {
        // Only speed depends on this: Git reads whatever has no true record.
        let filled = crate::jj_index_stats::fill(&self.root);
        if let Ok(left) = &filled {
            crate::phase_telemetry::attach(
                "jj_workspace_index_left_to_git",
                serde_json::json!(left),
            );
        }
        if filled.is_err()
            && let Ok(listed) = run_git(&self.root, &["ls-files", "-z"])
        {
            crate::phase_telemetry::add("jj_workspace_index_fill_failed", Duration::ZERO);
            let files = listed
                .split('\0')
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .collect::<Vec<_>>();
            crate::checkout_warm::read_ahead(&self.root, &files);
        }
        run_git(&self.root, &["switch", "-c", branch, revision]).map(|_| ())
    }

    /// Reattach Git HEAD after JJ detaches it during a rebase. JJ may have
    /// already exported the rewritten bookmark to the session branch. For
    /// a ref still at the old head, compare-and-swap prevents overwriting a
    /// concurrent branch edit. HEAD and the branch already resolve to the
    /// same commit, so change only the symbolic ref. A checkout would refuse
    /// JJ's unmerged index rather than preserving it for conflict resolution.
    pub(crate) fn reattach_rebased_session_branch(
        &self,
        branch: &str,
        old_head: &str,
        new_head: &str,
    ) -> Result<(), GitError> {
        let branch_ref = format!("refs/heads/{branch}");
        if let Err(error) = run_git(&self.root, &["update-ref", &branch_ref, new_head, old_head])
            && self.resolve_ref(&branch_ref).as_deref() != Some(new_head)
        {
            return Err(error);
        }
        run_git(&self.root, &["symbolic-ref", "HEAD", &branch_ref])?;
        Ok(())
    }
}
