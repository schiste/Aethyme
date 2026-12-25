//! The head that status and drift reports compare against.

use super::*;

impl Broker {
    /// The fetched default branch: the base sessions are compared against in
    /// place of integration, which nothing moves. `None` when no default
    /// branch is fetched. Never fetches.
    pub(crate) fn upstream_verification_head(&self) -> Option<(String, String)> {
        self.repo_handle().upstream_default()
    }

    /// The base a status or drift report compares against:
    /// [`Self::upstream_verification_head`] when there is one, otherwise
    /// [`Self::integration_head`].
    pub(crate) fn verification_head(&mut self) -> Result<(String, String), BrokerOpError> {
        match self.upstream_verification_head() {
            Some(head) => Ok(head),
            None => self.integration_head(),
        }
    }

    /// [`Self::verification_head`] without creating or moving any ref.
    pub(crate) fn verification_head_snapshot(&self) -> Result<(String, String), BrokerOpError> {
        match self.upstream_verification_head() {
            Some(head) => Ok(head),
            None => self.integration_head_snapshot(),
        }
    }

    pub(super) fn upstream_verification_base(&self) -> Option<VerificationBase> {
        let (reference, commit) = self.repo_handle().upstream_default()?;
        Some(VerificationBase {
            source: VERIFIED_AGAINST_UPSTREAM,
            reference,
            commit,
            fallback_reason: None,
        })
    }
}
