//! Choosing what to preempt under the pool lock.

use crate::environments::activity::{has_live_busy_marker, last_touch_ms};
use crate::environments::compile::{CompiledEnvironment, EnvironmentOwner};
use crate::environments::lifecycle::{Lifecycle, LifecycleError};
use crate::environments::store::EnvironmentPhase;
use serde_json::json;

impl Lifecycle {
    pub(super) fn make_room_locked(
        &mut self,
        requester: &CompiledEnvironment,
        now: i64,
    ) -> Result<Vec<String>, LifecycleError> {
        let Some(pool) = &requester.pool else {
            return Ok(Vec::new());
        };
        let used = self.pool_usage(&pool.lease_pool, &requester.env_id)?;
        let shortfall = (used + requester.units).saturating_sub(pool.limit);
        if shortfall == 0 {
            return Ok(Vec::new());
        }
        let min_active_ms = pool.min_active_seconds as i64 * 1000;
        let mut candidates = Vec::new();
        for record in self.store.list(None)? {
            let snapshot = &record.snapshot;
            let eligible = record.env_id != requester.env_id
                && record.phase == EnvironmentPhase::Active
                && matches!(record.owner, EnvironmentOwner::Worktree { .. })
                && snapshot
                    .pool
                    .as_ref()
                    .is_some_and(|p| p.lease_pool == pool.lease_pool)
                && snapshot.units > 0
                && snapshot.priority <= requester.priority
                && record.pinned_until.is_none_or(|until| until <= now)
                && !has_live_busy_marker(&self.root, &record.env_id)
                && now - self.active_since(&record)? >= min_active_ms;
            if eligible {
                let last = record
                    .last_activity_at
                    .unwrap_or(record.updated_at)
                    .max(last_touch_ms(&self.root, &record.env_id).unwrap_or(0));
                candidates.push((snapshot.priority, last, record));
            }
        }
        let available: u32 = candidates.iter().map(|(_, _, r)| r.snapshot.units).sum();
        if available < shortfall {
            return Ok(Vec::new());
        }
        candidates.sort_by_key(|(priority, last, _)| (*priority, *last));
        let mut freed = 0u32;
        let mut parked = Vec::new();
        let mut victims = Vec::new();
        for (_, _, record) in candidates {
            if freed >= shortfall {
                break;
            }
            if !self.preempt_one(&record.env_id, &requester.env_id, now) {
                continue;
            }
            freed += record.snapshot.units;
            self.store.note(
                &record.env_id,
                "preempted",
                &requester.env_id,
                Some(&json!({
                    "beneficiary": requester.env_id,
                    "shortfall_units": shortfall,
                    "pool": pool.name,
                })),
            )?;
            parked.push(record.env_id.clone());
            victims.push(record);
        }
        if !victims.is_empty() {
            self.mirror_preemption(requester, &pool.name, shortfall, &victims);
        }
        if !parked.is_empty() && self.store.get(&requester.env_id)?.is_some() {
            self.store.note(
                &requester.env_id,
                "preempted others",
                &self.actor,
                Some(&json!({
                    "victims": parked,
                    "shortfall_units": shortfall,
                    "freed_units": freed,
                    "complete": freed >= shortfall,
                })),
            )?;
        }
        Ok(parked)
    }
}
