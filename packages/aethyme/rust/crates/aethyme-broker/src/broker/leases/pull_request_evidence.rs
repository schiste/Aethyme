//! Evidence that a session's pull request was merged.

use super::*;

impl Broker {
    /// The pull requests of a session the merged-pull-request lane may close,
    /// and when the last of them merged; the decline otherwise.
    pub(super) fn merged_pull_request_evidence(
        &self,
        session: &crate::Session,
    ) -> Result<(crate::session_auto_close::PullRequestMerges, i64), LandedSessionDecline> {
        // A follow-up task started with `start --reuse` on a checkout the
        // broker created after its first session closed is adopted by
        // construction, yet the checkout is provably the broker's: same path
        // and branch as an earlier spawned session.
        let follow_up_on_spawned_checkout = session.origin == crate::SessionOrigin::Adopted
            && self
                .store_ref()
                .open_adopted_sessions_on_spawned_checkouts()
                .map_err(|_| LandedSessionDecline::LandingUnknown)?
                .contains(&session.id);
        if session.origin != crate::SessionOrigin::Spawned && !follow_up_on_spawned_checkout {
            return Err(LandedSessionDecline::Adopted);
        }
        // A follow-up task keeps its session for the longer of the landed and
        // abandonment windows, whoever holds it: the caller may be
        // unidentifiable and the previous holder gone, so neither holder
        // evidence nor two quiet hours prove that the new task is over.
        match self.follow_up_protected(session, follow_up_on_spawned_checkout) {
            Ok(false) => {}
            Ok(true) => return Err(LandedSessionDecline::RecentActivity),
            Err(reason) => return Err(reason),
        }
        let merges =
            crate::session_auto_close::PullRequestMerges::read(self.store_ref(), session.id)
                .ok_or(LandedSessionDecline::LandingUnknown)?;
        if merges.links.is_empty() {
            return Err(LandedSessionDecline::NoLandingEvidence);
        }
        let Some(merged_at) = merges.latest_merged_at() else {
            return Err(LandedSessionDecline::PullRequestUnmerged);
        };
        Ok((merges, merged_at))
    }

    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    pub(super) fn landed_session_is_safe_to_retire(&self, session: &crate::Session) -> bool {
        self.landed_session_decline(session, None).is_ok()
    }

    /// The landing proof for `session`, or why it cannot be retired as
    /// landed. The proof holds when no linked pull request is unmerged,
    /// automatic removal applies to the checkout, the fetched default branch
    /// holds every commit of its HEAD by the landing rule `finish` uses (a
    /// representation recorded against that branch, ancestry, or
    /// `default_branch_landing`, whose `landing_covers` keeps a follow-up
    /// commit after a squash unlanded), and the worktree holds nothing
    /// uncommitted, untracked, in progress or stashed. Ignored content keeps
    /// a close only when `[cleanup] ignored_directory_sweep` is on, since
    /// that sweep deletes ignored directories of closed checkouts without
    /// classifying them; otherwise the checkout-removal lanes classify it
    /// before any deletion.
    ///
    /// The content search runs only when a merged pull request, a
    /// representation or ancestry already suggests a landing, stops at
    /// `deadline` (`BudgetExhausted`), and is not repeated for a HEAD it
    /// already found unlanded against the same default-branch tip. The close
    /// path computes its one session deadline itself; this entry point is
    /// the proof alone, for tests.
    #[cfg(test)]
    pub(crate) fn landed_session_decline(
        &self,
        session: &crate::Session,
        deadline: Option<std::time::Instant>,
    ) -> Result<LandedProof, LandedSessionDecline> {
        let session_deadline = self.landed_proof_session_deadline(session.id, deadline);
        self.landed_session_decline_with_memo(session, deadline, session_deadline, true, false)
    }
}
