//! Ticket keys and ranks.

use super::*;

/// What a ticket's name fixes: deadline, enqueue time, PID and per-process
/// sequence. Together with the aged flag its contents carry it gives the
/// ticket's [`LifecycleRank`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct LifecycleTicketKey {
    pub(super) deadline_ns: u128,
    pub(super) enqueue_ns: u128,
    pub(super) pid: u32,
    pub(super) sequence: u64,
}

/// A ticket's place in the queue. Aged tickets come first, in enqueue order;
/// the rest by earliest deadline, then enqueue time; PID and sequence break
/// any tie. A total order derived from ticket name and contents only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LifecycleRank {
    pub(super) key: LifecycleTicketKey,
    pub(super) aged: bool,
}

impl LifecycleRank {
    /// A ticket that has not aged.
    #[cfg(test)]
    pub(super) fn fresh(key: LifecycleTicketKey) -> Self {
        Self { key, aged: false }
    }

    fn order(&self) -> (u8, u128, u128, u32, u64) {
        let key = self.key;
        if self.aged {
            (0, key.enqueue_ns, key.deadline_ns, key.pid, key.sequence)
        } else {
            (1, key.deadline_ns, key.enqueue_ns, key.pid, key.sequence)
        }
    }
}

impl Ord for LifecycleRank {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.order().cmp(&other.order())
    }
}

impl PartialOrd for LifecycleRank {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
