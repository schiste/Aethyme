//! The broker's way to reach GitHub and Git.

use super::*;

/// The production effects: coordinated writes made on behalf of the cleaned
/// session whose branch is deleted.
pub(super) struct BrokerCleanupEffects<'a> {
    pub(super) broker: &'a mut Broker,
    pub(super) reader: &'a dyn PullRequestReader,
    pub(super) repository: String,
    pub(super) remote: String,
    pub(super) target: crate::ResolvedRemoteTarget,
}

impl PullRequestBaseEffects for BrokerCleanupEffects<'_> {
    fn current_base(&self, repository: &str, number: i64) -> Result<String, String> {
        self.reader
            .pull_request(repository, number)
            .map(|pr| pr.base_branch)
    }

    fn set_base(
        &mut self,
        session_id: i64,
        repository: &str,
        number: i64,
        base: &str,
        cross_session: Option<i64>,
    ) -> Result<(), String> {
        crate::session_stack::BrokerPullRequestBases {
            broker: &mut *self.broker,
            reader: self.reader,
        }
        .set_base(session_id, repository, number, base, cross_session)
    }
}
