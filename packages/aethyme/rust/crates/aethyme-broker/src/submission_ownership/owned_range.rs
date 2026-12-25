//! Where a session's owned commits start.

use super::*;

impl<'a> OwnedRange<'a> {
    /// `None` when ownership is ambiguous, where the plan reports no pending
    /// owned commit.
    pub(super) fn select(
        repo: &GitRepo,
        checkpoint: &OwnershipCheckpoint<'a>,
        session_head: &str,
        base: &str,
    ) -> Option<Self> {
        let baseline = checkpoint.selected?;
        if repo.is_ancestor(baseline, session_head) {
            Some(Self::AfterBaseline(baseline))
        } else if checkpoint.accepted.is_none() && repo.is_ancestor(base, session_head) {
            Some(Self::BeyondBase(baseline))
        } else {
            None
        }
    }

    pub(super) fn baseline(&self) -> &'a str {
        match self {
            Self::AfterBaseline(baseline) | Self::BeyondBase(baseline) => baseline,
        }
    }

    /// Owned commits none of `bases` reaches, oldest first.
    pub(super) fn owned_outside(
        &self,
        repo: &GitRepo,
        session_head: &str,
        bases: &[&str],
    ) -> Result<Vec<String>, BrokerOpError> {
        let mut excluded = bases.to_vec();
        if let Self::AfterBaseline(baseline) = self {
            excluded.push(baseline);
        }
        Ok(repo.commits_excluding_all_oldest(session_head, &excluded)?)
    }
}
