//! Registering, reassigning and abandoning a lifecycle.

use super::*;

impl Broker {
    pub fn register_review_lifecycle(
        &mut self,
        session_id: i64,
        repository: &str,
        snapshot: &ReviewProviderSnapshot,
        now: i64,
    ) -> Result<ReviewLifecycleReport, BrokerOpError> {
        let policy = ReviewPolicy::load(&self.main_root_path())?;
        require_enabled(&policy)?;
        let target = crate::resolve_github_target(repository, &[])?;
        if target.coordination_key != snapshot.repository {
            return review_error("provider snapshot repository does not match --repo");
        }
        if snapshot.state != "OPEN" || !snapshot.is_draft {
            return review_error("review registration requires an open draft pull request");
        }
        validate_full_sha(&snapshot.head_sha)?;
        let session = self.store().session(session_id)?;
        if session.status.is_closed() {
            return review_error("review registration requires a live session");
        }
        let session_repo = crate::GitRepo::discover(Path::new(&session.worktree_path))?;
        let session_head = session_repo.head_commit()?;
        if session_head != snapshot.head_sha {
            return review_error(&format!(
                "pull request head {} does not equal session HEAD {}",
                snapshot.head_sha, session_head
            ));
        }
        let evidence_digest = snapshot_digest(snapshot);
        let (lifecycle, changed) = self.store().create_review_lifecycle(
            &NewReviewLifecycle {
                session_id,
                repository: target.coordination_key,
                target_branch: snapshot.target_branch.clone(),
                pr_number: snapshot.pr_number,
                commit_sha: snapshot.head_sha.clone(),
                evidence_digest,
            },
            now,
        )?;
        Ok(report(policy, lifecycle, changed, None))
    }

    pub fn reassign_review_lifecycle(
        &mut self,
        from_session_id: i64,
        to_session_id: i64,
        reason: &str,
        now: i64,
    ) -> Result<ReviewLifecycleReport, BrokerOpError> {
        let policy = ReviewPolicy::load(&self.main_root_path())?;
        require_enabled(&policy)?;
        if from_session_id == to_session_id {
            return review_error("review reassignment requires two different session ids");
        }
        let reason_digest = review_recovery_reason_digest(reason)?;
        let current = required_lifecycle(self, from_session_id)?;
        let from_session = self.store().session(from_session_id)?;
        if !from_session.status.is_closed() {
            return review_error(
                "review reassignment is only allowed from a closed session; finish the live owner or continue using it",
            );
        }
        let to_session = self.store().session(to_session_id)?;
        if to_session.status.is_closed() {
            return review_error("review reassignment requires a live destination session");
        }
        if let Some(existing) = self.store().review_lifecycle_for_session(to_session_id)? {
            return review_error(&format!(
                "destination session {to_session_id} already owns review lifecycle {} for {} PR #{}",
                existing.id, existing.repository, existing.pr_number
            ));
        }
        let checkout = crate::GitRepo::discover(Path::new(&to_session.worktree_path))?;
        let destination_head = checkout.head_commit()?;
        if destination_head != current.commit_sha {
            return review_error(&format!(
                "destination session HEAD {destination_head} does not equal lifecycle commit {}; preserve or submit the intended replacement before reassignment",
                current.commit_sha
            ));
        }
        let lifecycle = self.store().reassign_review_lifecycle(
            current.id,
            from_session_id,
            to_session_id,
            &reason_digest,
            now,
        )?;
        Ok(report(policy, lifecycle, true, None))
    }

    pub fn abandon_review_lifecycle(
        &mut self,
        session_id: i64,
        reason: &str,
        now: i64,
    ) -> Result<ReviewLifecycleAbandonReport, BrokerOpError> {
        let policy = ReviewPolicy::load(&self.main_root_path())?;
        require_enabled(&policy)?;
        let reason_digest = review_recovery_reason_digest(reason)?;
        let current = required_lifecycle(self, session_id)?;
        let lifecycle =
            self.store()
                .abandon_review_lifecycle(current.id, session_id, &reason_digest, now)?;
        Ok(ReviewLifecycleAbandonReport {
            next_action: format!(
                "register {} PR #{} under a live session with `aethyme broker advanced review register --session <id> --repo {} --pr {}`",
                lifecycle.repository,
                lifecycle.pr_number,
                lifecycle
                    .repository
                    .strip_prefix("github.com/")
                    .unwrap_or(&lifecycle.repository),
                lifecycle.pr_number
            ),
            lifecycle,
            abandoned: true,
        })
    }
}
