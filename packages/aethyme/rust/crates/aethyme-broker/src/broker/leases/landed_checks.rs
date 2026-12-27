//! Preconditions of a landed close and the recheck of its proof.

use super::*;

impl Broker {
    /// The cheap part of the landed proof: linked pull requests and cleanup
    /// policy, read from the database and the repository config.
    pub(super) fn landed_session_preconditions(
        &self,
        session: &crate::Session,
    ) -> Result<(), LandedSessionDecline> {
        match self
            .store_ref()
            .session_has_unmerged_pull_request_link(session.id)
        {
            Ok(false) => {}
            Ok(true) => return Err(LandedSessionDecline::PullRequestUnmerged),
            Err(_) => return Err(LandedSessionDecline::LandingUnknown),
        }
        let policy = crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root())
            .map_err(|_| LandedSessionDecline::PolicyUnavailable)?;
        if !policy.auto_remove {
            return Err(LandedSessionDecline::AutoRemoveDisabled);
        }
        if policy.is_pinned(std::path::Path::new(&session.worktree_path)) {
            return Err(LandedSessionDecline::Pinned);
        }
        Ok(())
    }

    /// Re-check a landed proof under the session and lifecycle claims without
    /// searching again: the preconditions still hold, HEAD is the proved
    /// head, the default branch has not moved, and nothing uncommitted,
    /// untracked or in progress appeared. Ignored content is not listed
    /// again: the proof decided it under the same policy.
    pub(super) fn landed_proof_still_holds(
        &self,
        session: &crate::Session,
        proof: &LandedProof,
        deadline: Option<std::time::Instant>,
        session_deadline: Option<std::time::Instant>,
    ) -> Option<LandedSessionDecline> {
        // Bounded by the judgement's one session deadline; a listing it
        // stops is `proof_timed_out`, never a change in the checkout.
        let _git_deadline = session_deadline.map(crate::git::limit_git_until);
        if let Err(reason) = self.landed_session_preconditions(session) {
            return Some(reason);
        }
        if self.parked_holds_unsaved_work(session) {
            return Some(LandedSessionDecline::WorktreeUnclean);
        }
        let worktree = std::path::Path::new(&session.worktree_path);
        let parked_head = self.parked_head(session);
        match current_checkout_head(worktree).or_else(|| parked_head.clone()) {
            Some(head) if head == proof.head => {}
            Some(_) => return Some(LandedSessionDecline::MovedBeforeClose),
            None => return Some(LandedSessionDecline::WorktreeUnavailable),
        }
        match self.repo_handle().upstream_default() {
            Some((_, tip)) if tip == proof.upstream_tip => {}
            Some(_) => return Some(LandedSessionDecline::UpstreamMoved),
            None => {
                return Some(stopped_listing_decline(
                    deadline,
                    session_deadline,
                    LandedSessionDecline::UpstreamMoved,
                ));
            }
        }
        let Ok(policy) = crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root()) else {
            return Some(LandedSessionDecline::PolicyUnavailable);
        };
        match if parked_head.is_some() {
            Ok(None)
        } else {
            crate::auto_cleanup::uncommitted_reason(
                worktree,
                Some(session.branch.as_str()),
                self.main_root(),
                &policy,
            )
        } {
            Ok(None) => None,
            Ok(Some(reason)) => {
                // The reproof may have skipped this listing, so this is
                // where the kind of content that keeps the session is seen.
                crate::phase_telemetry::add(
                    worktree_unclean_counter(crate::auto_cleanup::kept_reason_code(&reason)),
                    std::time::Duration::ZERO,
                );
                Some(LandedSessionDecline::WorktreeUnclean)
            }
            Err(_) => Some(stopped_listing_decline(
                deadline,
                session_deadline,
                LandedSessionDecline::WorktreeUnavailable,
            )),
        }
    }
}
