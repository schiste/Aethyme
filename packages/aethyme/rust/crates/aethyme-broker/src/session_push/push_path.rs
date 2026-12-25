//! Which way a push attempt goes and the lease it uses.

use super::*;

/// One attempt of [`Broker::push_session`].
pub(super) enum PushAttempt {
    Pushed(Box<SessionPushReport>),
    /// The remote branch was not where the attempt decided to push against;
    /// nothing was pushed. `tip` is what was read there (`None`: no branch).
    RemoteTipMoved {
        remote: String,
        tip: Option<String>,
    },
}

/// How `broker push` sends the session branch, decided by
/// [`Broker::push_path`] against the tip the remote branch holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PushPath {
    /// The remote branch is absent or an ancestor of HEAD: a plain push,
    /// which Git refuses rather than letting it replace anything.
    FastForward,
    /// A rewritten branch, leased against the oid the last `broker push`
    /// recorded for this session.
    LeaseRecorded(String),
    /// A rewritten branch, leased against an oid a succeeded journaled push
    /// of this session sent to this branch on this remote.
    LeaseJournalProven(String),
}

impl PushPath {
    /// The oid a lease expects the remote branch to hold.
    pub(super) fn lease(&self) -> Option<&str> {
        match self {
            Self::FastForward => None,
            Self::LeaseRecorded(oid) | Self::LeaseJournalProven(oid) => Some(oid),
        }
    }

    /// The `phase_counts` counter recording that this path was chosen.
    pub(super) fn counter(&self) -> &'static str {
        match self {
            Self::FastForward => "push_plain_fast_forward",
            Self::LeaseRecorded(_) => "push_lease_recorded",
            Self::LeaseJournalProven(_) => "push_lease_journal_proven",
        }
    }

    /// Whether `observed`, the tip the push lock's remote read saw, still
    /// allows this path: a plain push needs the remote at an ancestor of
    /// `head` (or absent), a lease needs it at exactly the leased oid.
    pub(super) fn holds(&self, repo: &GitRepo, head: &str, observed: Option<&str>) -> bool {
        match self.lease() {
            None => observed.is_none_or(|tip| tip == head || repo.is_ancestor(tip, head)),
            Some(oid) => observed == Some(oid),
        }
    }
}
