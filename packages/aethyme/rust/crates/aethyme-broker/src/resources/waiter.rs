//! Settling and withdrawing a waiter, and renewing a lease.

use super::*;

impl HostResourceCoordinator {
    /// Waiter bookkeeping after a refused attempt, in its own transaction so
    /// the refused attempt's opportunistic sweep stays rolled back: reap dead
    /// waiters, then register (or refresh) this waiter when it may wait, or
    /// remove its row when it may not. Returns the live waiters afterwards.
    #[allow(
        clippy::too_many_arguments,
        reason = "bookkeeping binds the refused attempt's identity and findings explicitly"
    )]
    pub(super) fn settle_waiter(
        &mut self,
        request: &HostResourceRequest,
        digest: &str,
        demands: &[wait_queue::WaiterDemand],
        contended: Option<&[wait_queue::WaiterDemand]>,
        registration: Option<&wait_queue::WaitRegistration>,
        withdraw: bool,
        now: i64,
    ) -> Result<Vec<wait_queue::QueuedWaiter>, HostResourceError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (live, _) = wait_queue::reap_dead_waiters(&tx, now)?;
        let own = live
            .iter()
            .find(|waiter| waiter.request_id == request.request_id);
        match registration {
            Some(registration) => {
                if own.is_some_and(|own| own.request_digest != digest) {
                    return Err(HostResourceError::IdempotencyMismatch(
                        request.request_id.clone(),
                    ));
                }
                let reserved = wait_queue::next_reservation(demands, contended, own);
                wait_queue::register_waiter(
                    &tx,
                    request,
                    digest,
                    demands,
                    &reserved,
                    registration,
                    own,
                    now,
                )?;
            }
            None if withdraw => {
                wait_queue::delete_waiter(&tx, &request.request_id, None)?;
            }
            None => {}
        }
        let refreshed = wait_queue::live_waiters(&tx, now)?;
        tx.commit()?;
        Ok(refreshed)
    }

    pub(super) fn withdraw_waiter(
        &mut self,
        request_id: &str,
        pid: i64,
    ) -> Result<(), HostResourceError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        wait_queue::delete_waiter(&tx, request_id, Some(pid))?;
        tx.commit()?;
        Ok(())
    }

    pub fn renew(
        &mut self,
        lease_id: &str,
        generation: u64,
        token: &str,
        ttl_seconds: u64,
    ) -> Result<HostResourceLease, HostResourceError> {
        validate_ttl(ttl_seconds)?;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        quarantine_reclaimable(&tx, now)?;
        verify_ownership(&tx, lease_id, generation, token, true)?;
        let expires = now.saturating_add((ttl_seconds as i64).saturating_mul(1_000));
        tx.execute(
            "UPDATE resource_leases SET expires_at=?2,updated_at=?3 WHERE lease_id=?1",
            params![lease_id, expires, now],
        )?;
        let lease = load_lease(&tx, "lease_id", lease_id)?
            .ok_or_else(|| HostResourceError::LeaseNotFound(lease_id.into()))?;
        tx.commit()?;
        Ok(lease)
    }
}
