//! How long a child of a shared directory may stay idle.

use super::*;

pub(in super::super) fn child_candidate(item: &Item, child: &Child, reason: Reason) -> Candidate {
    Candidate {
        class: item.class,
        root_kind: item.root_kind,
        root: item.root.clone(),
        relative: format!("{}/{}", item.name, child.name),
        bytes: child.bytes,
        newest_ms: child.newest_ms.max(child.ctime_ms),
        reason,
        expires_ms: None,
        allow_unlanded: false,
    }
}

/// When a child was last used: its newest change, else its status-change
/// time; `None` when neither is known (then it is kept).
pub(super) fn last_used(child: &Child) -> Option<u64> {
    [child.newest_ms, child.ctime_ms]
        .into_iter()
        .find(|ms| *ms > 0)
}

/// How the children of an entry evicted child by child are judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct ChildRule {
    pub(in super::super) idle: Duration,
    pub(in super::super) expire: Option<Duration>,
    /// Day-named children ([`Policy::DailyChildren`]): a past day's goes once
    /// unchanged this long; today's never goes.
    pub(in super::super) past_day_idle: Option<Duration>,
}

impl ChildRule {
    /// The rule of an entry's policy, if it is evicted child by child.
    pub(in super::super) fn of(policy: Policy) -> Option<Self> {
        match policy {
            Policy::LruChildren { idle, expire } => Some(Self {
                idle,
                expire,
                past_day_idle: None,
            }),
            Policy::DailyChildren {
                idle,
                expire,
                past_day_idle,
            } => Some(Self {
                idle,
                expire: Some(expire),
                past_day_idle: Some(past_day_idle),
            }),
            _ => None,
        }
    }

    /// How long `child` must be unchanged before it may go, or why it may
    /// never go now.
    pub(in super::super) fn idle_for(
        &self,
        child: &str,
        now: u64,
    ) -> Result<Duration, &'static str> {
        match self.past_day_idle.map(|past_day_idle| {
            (
                past_day_idle,
                crate::node_compile_cache::past_day(child, now),
            )
        }) {
            Some((_, Some(false))) => Err("today's directory, still in use"),
            Some((past_day_idle, Some(true))) => Ok(past_day_idle),
            _ => Ok(self.idle),
        }
    }
}
