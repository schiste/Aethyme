//! Pool usage and making room.

use super::POOL_LOCK_WAIT;
use crate::environments::compile::CompiledEnvironment;
use crate::environments::lifecycle::{Lifecycle, LifecycleError};
use crate::environments::spec::Preempt;
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord};
use crate::resources::HostLeaseState;

impl Lifecycle {
    /// Units held in `lease_pool` by live leases, excluding `except`'s own.
    pub(super) fn pool_usage(&self, lease_pool: &str, except: &str) -> Result<u32, LifecycleError> {
        Ok(self
            .coordinator
            .list(false)?
            .iter()
            .filter(|lease| lease.state != HostLeaseState::Released && lease.run_id != except)
            .flat_map(|lease| lease.allocations.iter())
            .filter(|allocation| allocation.kind == "capacity" && allocation.value == lease_pool)
            .filter_map(|allocation| allocation.units)
            .sum())
    }

    /// When the environment last became active. `transitions` returns the
    /// newest rows oldest first, so search from the end.
    pub(super) fn active_since(&self, record: &EnvironmentRecord) -> Result<i64, LifecycleError> {
        Ok(self
            .store
            .transitions(&record.env_id, 200)?
            .iter()
            .rev()
            .find(|t| t.to == EnvironmentPhase::Active && t.from != Some(EnvironmentPhase::Active))
            .map_or(record.updated_at, |t| t.at))
    }

    /// Park victims so `requester` fits in its pool. Returns the parked ids;
    /// empty when no preemption is configured, none is needed, another
    /// preempter of the pool held it too long, or the eligible victims could
    /// not free the whole shortfall.
    pub fn make_room(
        &mut self,
        requester: &CompiledEnvironment,
        now: i64,
    ) -> Result<Vec<String>, LifecycleError> {
        let Some(pool) = &requester.pool else {
            return Ok(Vec::new());
        };
        if pool.preempt != Preempt::ParkLru {
            return Ok(Vec::new());
        }
        // Preempters of one pool run one at a time. One that held the pool
        // too long: wait for capacity as with `preempt = "none"` instead.
        let key = format!("aethyme-env-preempt:{}", pool.lease_pool);
        self.exclusive(&requester.repository, &key, POOL_LOCK_WAIT, |this| {
            this.make_room_locked(requester, now)
        })
        .unwrap_or_else(|| Ok(Vec::new()))
    }
}
