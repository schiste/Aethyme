//! Sweeping orphans and renewing leases.

use super::{
    CAPACITY_GRANT, Lifecycle, LifecycleError, MAX_DESTROY_RETRIES, RESERVATION_GRANT,
    destroy_retry_backoff_ms, now_ms, read_grant, write_grant,
};
use crate::environments::store::EnvironmentPhase;
use std::path::Path;

impl Lifecycle {
    /// Destroy environments whose worktree no longer exists, and retry
    /// failed destroys a bounded number of times. Returns ids it acted on.
    pub fn sweep_orphans(&mut self) -> Result<Vec<String>, LifecycleError> {
        let mut acted = Vec::new();
        for record in self.store.list(None)? {
            if record.phase == EnvironmentPhase::Destroying {
                continue;
            }
            let orphaned = record.phase.retains_worktree()
                && record
                    .worktree_root
                    .as_deref()
                    .is_some_and(|root| !Path::new(root).exists());
            // A failed destroy is retried with backoff, at most
            // MAX_DESTROY_RETRIES times, orphaned or not (#1521): a cause that
            // persists (no container engine) must not repeat every tick.
            let mut failures = 0;
            if record.phase == EnvironmentPhase::DestroyFailed {
                let failed: Vec<i64> = self
                    .store
                    .transitions(&record.env_id, 200)?
                    .iter()
                    .filter(|t| t.to == EnvironmentPhase::DestroyFailed)
                    .map(|t| t.at)
                    .collect();
                failures = failed.len();
                let due = failed
                    .last()
                    .is_none_or(|last| now_ms() - last >= destroy_retry_backoff_ms(failures));
                if failures >= MAX_DESTROY_RETRIES || !due {
                    continue;
                }
            } else if !orphaned {
                continue;
            }
            acted.push(record.env_id.clone());
            // The outcome is recorded on the environment (destroyed or
            // destroy_failed with its error); keep sweeping the rest.
            if let Err(error) = self.down(&record.env_id, None) {
                let attempt = failures + 1;
                if attempt >= MAX_DESTROY_RETRIES {
                    eprintln!(
                        "warning: aethyme gave up destroying environment {} after {attempt} attempts: {error}; fix the cause, then run `aethyme env down {}`",
                        record.env_id, record.env_id
                    );
                } else {
                    eprintln!(
                        "warning: aethyme could not destroy orphaned environment {} (attempt {attempt} of {MAX_DESTROY_RETRIES}, next in {}s): {error}",
                        record.env_id,
                        destroy_retry_backoff_ms(attempt) / 1000
                    );
                }
            }
        }
        Ok(acted)
    }

    /// Renew leases that will expire within a third of their lifetime.
    pub fn renew_leases(&mut self) -> Result<(), LifecycleError> {
        for record in self.store.list(None)? {
            if !record.phase.retains_worktree() {
                continue;
            }
            for name in [RESERVATION_GRANT, CAPACITY_GRANT] {
                let Some(mut grant) = read_grant(&self.root, &record.env_id, name) else {
                    continue;
                };
                let ttl = if name == RESERVATION_GRANT {
                    super::super::compile::RESERVATION_TTL_SECONDS
                } else {
                    super::super::compile::CAPACITY_TTL_SECONDS
                };
                let remaining = grant.lease.expires_at - now_ms() / 1000;
                if remaining > (ttl as i64) * 2 / 3 {
                    continue;
                }
                if let Ok(lease) = self.coordinator.renew(
                    &grant.lease.lease_id,
                    grant.lease.generation,
                    &grant.ownership_token,
                    ttl,
                ) {
                    grant.lease = lease;
                    write_grant(&self.root, &record.env_id, name, &grant)?;
                }
            }
        }
        Ok(())
    }
}
