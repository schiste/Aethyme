//! What a waiter shares with others.

use super::*;

impl QueuedWaiter {
    pub(super) fn units_on(&self, pool: &str) -> u64 {
        self.reserved()
            .iter()
            .filter(|demand| demand.kind == "capacity" && demand.value == pool)
            .filter_map(|demand| demand.units)
            .fold(0, u64::saturating_add)
    }

    pub(super) fn shares_any(&self, demands: &[WaiterDemand]) -> bool {
        demands.iter().any(|demand| self.shares(demand))
    }

    /// Whether this waiter currently reserves the same pool or key.
    pub(super) fn shares(&self, demand: &WaiterDemand) -> bool {
        self.reserved()
            .iter()
            .any(|own| own.kind == demand.kind && own.value == demand.value)
    }

    /// Smallest limit this waiter reserved the pool under.
    pub(super) fn limit_on(&self, pool: &str) -> Option<u32> {
        self.reserved()
            .iter()
            .filter(|demand| demand.kind == "capacity" && demand.value == pool)
            .filter_map(|demand| demand.limit)
            .min()
    }
}
