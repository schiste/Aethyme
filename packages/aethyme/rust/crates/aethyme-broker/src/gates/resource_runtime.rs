//! Holding a gate's host resources.

use super::*;

pub(super) struct GateResourceRuntime {
    pub(super) grant: crate::HostResourceGrant,
    pub(super) ttl_seconds: u64,
    pub(super) resource_db_path: PathBuf,
}

pub(super) struct ManagedGateCacheRuntime {
    pub(super) directory: PathBuf,
    pub(super) provenance: ManagedGateCacheProvenance,
}

impl GateResourceRuntime {
    /// Unknown writer liveness retains named allocations. A shell exit or
    /// closed output pipe does not establish that its descendants are gone.
    pub(super) fn finish(&mut self, writers_quiescent: bool) -> Option<String> {
        if writers_quiescent {
            return self
                .release()
                .err()
                .map(|error| format!("host resource release failed: {error}"));
        }
        let retained = crate::HostResourceCoordinator::open(&self.resource_db_path).and_then(
            |mut coordinator| {
                coordinator.quarantine(
                    &self.grant.lease.lease_id,
                    self.grant.lease.generation,
                    &self.grant.ownership_token,
                )
            },
        );
        let detail = match retained {
            Ok(lease) => {
                self.grant.lease = lease;
                "host resource lease quarantined".to_string()
            }
            Err(error) => format!("host resource lease retained; quarantine failed: {error}"),
        };
        Some(format!(
            "gate writer cleanup could not be confirmed; {detail}; inspect exact lease {} generation {} before reconciliation",
            self.grant.lease.lease_id, self.grant.lease.generation,
        ))
    }

    /// Extend the lease by its TTL. A gate holding its grant while it waits
    /// for a verification slot renews it here; a running gate renews it from
    /// its renewal thread.
    pub(super) fn renew(&mut self) -> Result<(), crate::HostResourceError> {
        let mut coordinator = crate::HostResourceCoordinator::open(&self.resource_db_path)?;
        self.grant.lease = coordinator.renew(
            &self.grant.lease.lease_id,
            self.grant.lease.generation,
            &self.grant.ownership_token,
            self.ttl_seconds,
        )?;
        Ok(())
    }

    /// How often a held lease is renewed: a third of its TTL, and at least
    /// every heartbeat, as the running gate's renewal thread does.
    pub(super) fn renewal_interval(&self) -> Duration {
        Duration::from_secs((self.ttl_seconds / 3).max(1)).min(heartbeat_interval())
    }

    pub(super) fn release(&mut self) -> Result<(), crate::HostResourceError> {
        let mut coordinator = crate::HostResourceCoordinator::open(&self.resource_db_path)?;
        self.grant.lease = coordinator.release(
            &self.grant.lease.lease_id,
            self.grant.lease.generation,
            &self.grant.ownership_token,
        )?;
        // The gate wrote its managed cache: the storage worker re-measures
        // it first instead of waiting for its turn.
        if let Some(host_state) = self.resource_db_path.parent() {
            let prefix = managed_cache_lease_name("", "");
            // Placed on an adopted storage root (`[placement]`), the cache
            // is that root's `gates` entry, not the host cache's.
            let kind = {
                use crate::storage_ledger::placement;
                if placement::resolve(host_state, placement::Data::GateCaches)
                    .on_storage()
                    .is_some()
                {
                    crate::storage_ledger::RootKind::Storage
                } else {
                    crate::storage_ledger::RootKind::HostCache
                }
            };
            for allocation in &self.grant.lease.allocations {
                if let Some(rest) = allocation.value.strip_prefix(prefix.trim_end_matches(':'))
                    && let Some((repository, key)) = rest.trim_start_matches(':').split_once(':')
                {
                    crate::storage_ledger::note_written(
                        host_state,
                        kind,
                        &format!("gates/{repository}/{key}"),
                    );
                }
            }
        }
        Ok(())
    }
}
