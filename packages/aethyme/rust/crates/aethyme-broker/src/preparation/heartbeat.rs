//! Renewing the cache and the preparation heartbeat.

use super::*;

/// The cache lease is already ticking while a preparation waits for a slot.
/// Match the step heartbeat cadence using the lease's actual expiration,
/// including time spent setting up the package store before joining the queue.
pub(super) fn renew_cache_for_install_slot(
    coordinator: Option<&mut HostResourceCoordinator>,
    grant: Option<&mut crate::HostResourceGrant>,
    now: i64,
) -> Result<(), crate::HostResourceError> {
    let Some(grant) = grant else { return Ok(()) };
    let remaining_ms = grant.lease.expires_at.saturating_sub(now);
    let renewal_floor_ms = (PREPARATION_LEASE_TTL_SECONDS * 2 / 3 * 1000) as i64;
    if remaining_ms > renewal_floor_ms {
        return Ok(());
    }
    let _span = crate::phase_telemetry::span("install_slot_cache_renewal");
    let coordinator = coordinator.ok_or_else(|| {
        crate::HostResourceError::InvalidRequest(
            "cache coordinator unavailable during install slot admission".into(),
        )
    })?;
    coordinator.renew_unless_busy(grant, PREPARATION_LEASE_TTL_SECONDS)?;
    Ok(())
}

/// Keep the recovery reserve observable while a preparation command is running.
/// This is cooperative pressure detection, not a byte quota: a filesystem call
/// may stall and a writer may consume space between observations.
pub(super) struct PreparationHeartbeat {
    pub(super) next_storage_check: Instant,
    pub(super) next_renewal: Instant,
}

impl PreparationHeartbeat {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            next_storage_check: now,
            next_renewal: now + PREPARATION_RENEWAL_INTERVAL,
        }
    }

    pub(super) fn tick(
        &mut self,
        now: Instant,
        storage: impl FnOnce() -> Result<(), PreparationError>,
        renew: impl FnOnce() -> Result<(), PreparationError>,
    ) -> Result<(), BrokerOpError> {
        if now >= self.next_storage_check {
            storage()?;
            self.next_storage_check = now + PREPARATION_STORAGE_CHECK_INTERVAL;
        }
        if now >= self.next_renewal {
            renew()?;
            self.next_renewal = now + PREPARATION_RENEWAL_INTERVAL;
        }
        Ok(())
    }
}
