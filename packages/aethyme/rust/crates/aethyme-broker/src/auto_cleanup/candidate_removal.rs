//! Removing one checkout after its last checks.

use super::*;

impl Broker {
    pub(super) fn remove_auto_cleanup_candidate(
        &mut self,
        candidate: &AutoCleanupCandidate,
        proof: &ContainmentProof,
    ) -> Result<(), BrokerOpError> {
        let first = candidate
            .sessions
            .first()
            .map(|session| session.id)
            .unwrap_or_default();
        // A checkout the retirement lane kept on purpose or already moved
        // into the trash is that lane's: this lane never acts on it too.
        if candidate
            .sessions
            .iter()
            .any(|session| self.checkout_retirement_owns(session.id))
        {
            return Err(crate::BrokerError::Io {
                path: candidate.worktree.clone(),
                source: std::io::Error::other("owned by the checkout retirement lane"),
            }
            .into());
        }
        self.refuse_live_checkout(first, &candidate.worktree)?;
        // Durable before Git deletes anything: only this record lets a later
        // pass finish a removal that stopped part-way.
        self.record_removal_attempt(&candidate.worktree, candidate.spawned_owner.id, &proof.head)?;
        // Forced: the proofs above are stricter than Git's own check, and the
        // only untracked file they let through is Finder's `.DS_Store`, which
        // a plain `worktree remove` refuses.
        let git_removal_started = Instant::now();
        #[cfg(test)]
        if GIT_REMOVAL_FAILS_PART_WAY.with(std::cell::Cell::get) {
            note_git_removal_time(Duration::from_millis(1));
            return Err(crate::BrokerError::Io {
                path: candidate.worktree.clone(),
                source: std::io::Error::other("simulated removal stopped part-way"),
            }
            .into());
        }
        let git_removal =
            self.remove_checkout_through_trash(&candidate.spawned_owner, &candidate.worktree, true);
        note_git_removal_time(git_removal_started.elapsed());
        git_removal?;
        ensure_auto_cleanup_path_absent(&candidate.worktree)?;
        let branch = candidate.branch();
        if self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{branch}"))
            .as_deref()
            == Some(proof.head.as_str())
        {
            // Only the exact proved head is deleted; a branch that moved is
            // somebody's and stays. The checked delete refuses a race.
            self.repo_handle()
                .delete_branch_ref_checked(branch, &proof.head)?;
        }
        for session in &candidate.sessions {
            self.store()
                .set_session_status(session.id, crate::SessionStatus::Cleaned, None)?;
        }
        self.clear_removal_attempt(&candidate.worktree);
        Ok(())
    }
}
