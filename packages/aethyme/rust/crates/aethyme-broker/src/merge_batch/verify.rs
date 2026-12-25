//! Verifying a batch and checking it is still current.

use super::*;

impl Broker {
    pub(crate) fn verify_batch(
        &mut self,
        coordinator_id: i64,
        request: BatchRequest,
        cache: crate::gates::CachePolicy,
    ) -> Result<BatchVerification, BrokerOpError> {
        self.verify_batch_in_slot(coordinator_id, request, cache, None)
    }

    pub(super) fn batch_is_current(
        &self,
        repo: &GitRepo,
        base: &str,
        members: &[BatchMember],
    ) -> Result<bool, BrokerOpError> {
        let Some(default) = crate::session_push::tracked_default(repo) else {
            return Ok(false);
        };
        if default.commit != base {
            return Ok(false);
        }
        for member in members {
            let session = self.store_ref().session(member.session_id)?;
            if session.status.is_closed() {
                return Ok(false);
            }
            let (head, published) = self.session_push_tips(&session, Some(&default))?;
            if head != member.head || published.as_deref() != Some(&member.head) {
                return Ok(false);
            }
            let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
            if checkout.root() == repo.root()
                || checkout.root() != Path::new(&session.worktree_path)
                || checkout.main_root()? != repo.root()
                || require_session_checkout_identity(&session, &checkout, Some(&member.head))
                    .is_err()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
