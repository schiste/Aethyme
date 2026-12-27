//! Whether a session never did any work.

use super::*;

impl Broker {
    /// The no-work window from the retention policy, in milliseconds; `0`
    /// (disabled) when the policy cannot be read.
    pub(crate) fn no_work_window_ms(&self) -> i64 {
        crate::load_retention_policy(&self.main_root)
            .map(|policy| policy.no_work_abandonment_window_ms())
            .unwrap_or(0)
    }

    /// The no-work lane's own conditions, read under the session operation
    /// guard and the repository lifecycle claim immediately before the close:
    /// HEAD equals the recorded diff base (read from Git now), the checkout
    /// is clean under the shared cleanup classifier, no pull request recorded
    /// for the session is unmerged (unreadable state does not qualify), and
    /// the session has no merge-queue entry. `None` when all hold.
    pub(super) fn no_work_decline(
        &self,
        session: &crate::Session,
    ) -> Option<AbandonmentKeepReason> {
        if session.origin != crate::SessionOrigin::Spawned {
            return Some(AbandonmentKeepReason::NoWorkAdopted);
        }
        let worktree = std::path::Path::new(&session.worktree_path);
        // HEAD must be the session branch itself, and that branch must still
        // be its diff base: a detached HEAD or another branch at the base
        // can hide commits on the session branch.
        // A parked session has no checkout: the branch ref, which its
        // parked record says is where its checkout was, is all there is.
        // A parked session that held unsaved work is not a clean checkout
        // (and has no checkout to read): it is never "no work".
        if self.parked_holds_unsaved_work(session) {
            return Some(AbandonmentKeepReason::NoWorkWorktreeDirty);
        }
        let parked = self.parked_head(session).is_some();
        let Ok(checkout) =
            crate::git::GitRepo::discover(if parked { self.main_root() } else { worktree })
        else {
            return Some(AbandonmentKeepReason::NoWorkSessionCommits);
        };
        let branch_ref = format!("refs/heads/{}", session.branch);
        if !parked && checkout.symbolic_ref("HEAD").as_deref() != Some(branch_ref.as_str()) {
            return Some(AbandonmentKeepReason::NoWorkSessionCommits);
        }
        match (
            checkout.resolve_ref(&branch_ref),
            session.diff_base.as_deref(),
        ) {
            (Some(tip), Some(base)) if tip == base => {}
            _ => return Some(AbandonmentKeepReason::NoWorkSessionCommits),
        }
        let Ok(policy) = crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root()) else {
            return Some(AbandonmentKeepReason::NoWorkWorktreeDirty);
        };
        match if parked {
            Ok(None)
        } else {
            crate::auto_cleanup::uncommitted_reason(
                worktree,
                Some(session.branch.as_str()),
                self.main_root(),
                &policy,
            )
        } {
            Ok(None) => {}
            Ok(Some(_)) | Err(_) => return Some(AbandonmentKeepReason::NoWorkWorktreeDirty),
        }
        match crate::session_auto_close::PullRequestMerges::read(self.store_ref(), session.id) {
            Some(merges) if merges.links.iter().all(|(_, _, merged)| merged.is_some()) => {}
            Some(_) => return Some(AbandonmentKeepReason::NoWorkPullRequestOpen),
            None => return Some(AbandonmentKeepReason::NoWorkPullRequestUnknown),
        }
        match self.store_ref().latest_merge_queue_for_session(session.id) {
            Ok(None) => None,
            Ok(Some(_)) | Err(_) => Some(AbandonmentKeepReason::NoWorkMergeQueue),
        }
    }

    /// Whether the landed proof would answer `no_session_commits`, with HEAD
    /// read from the checkout's files: HEAD is the diff base, no pull request
    /// merged, and HEAD is not recorded as landed. False when anything is
    /// unreadable or unusual.
    pub(super) fn has_no_session_commits_by_files(&self, session: &crate::Session) -> bool {
        let Some(base) = session.diff_base.as_deref() else {
            return false;
        };
        let Ok(Some((git_dir, common_dir))) =
            checkout_git_dirs(std::path::Path::new(&session.worktree_path))
        else {
            return false;
        };
        let Ok(Some(head)) = read_head_commit(&git_dir, &common_dir) else {
            return false;
        };
        head == base
            && matches!(
                self.store_ref()
                    .session_has_merged_pull_request_link(session.id),
                Ok(false)
            )
            && matches!(
                self.store_ref().session_representation(session.id, &head),
                Ok(None)
            )
    }
}
