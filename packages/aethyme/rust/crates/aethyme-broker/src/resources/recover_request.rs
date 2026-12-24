//! Recovering a request and starting a wait.

use super::*;

impl HostResourceCoordinator {
    /// Read an existing grant for an exact durable request after a caller crash.
    /// This never acquires capacity, renews a lease or changes its generation.
    /// The caller must already own its private recovery journal and run lock.
    pub(crate) fn recover_request(
        &self,
        request: &HostResourceRequest,
    ) -> Result<Option<HostResourceGrant>, HostResourceError> {
        self.recover_request_inner(request, false)
    }

    // Keep supervised recovery internal until a durable service journal and
    // recovery lock bind the caller. An exact request is identity, not a public
    // capability to retrieve another controller's private ownership token.
    pub(super) fn recover_request_inner(
        &self,
        request: &HostResourceRequest,
        supervised: bool,
    ) -> Result<Option<HostResourceGrant>, HostResourceError> {
        validate_request(request)?;
        let digest = if supervised {
            supervised_request_digest(request)?
        } else {
            request_digest(request)?
        };
        // Read identity, state, allocations and hold from one SQLite snapshot.
        // Reconciliation may settle the grant concurrently; recovery must not
        // combine a pre-settlement token with post-settlement hold observations.
        let tx = self.conn.unchecked_transaction()?;
        let found = tx
            .query_row(
                "SELECT request_digest,ownership_token FROM resource_leases WHERE request_id=?1",
                [&request.request_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let Some((existing_digest, token)) = found else {
            return Ok(None);
        };
        if existing_digest != digest {
            return Err(HostResourceError::IdempotencyMismatch(
                request.request_id.clone(),
            ));
        }
        let lease = load_lease(&tx, "request_id", &request.request_id)?
            .ok_or_else(|| HostResourceError::LeaseNotFound(request.request_id.clone()))?;
        if supervised
            && lease.state != HostLeaseState::Released
            && !has_supervised_capacity_hold(&tx, &lease.lease_id, lease.generation)?
        {
            return Err(HostResourceError::InvalidRequest(
                "supervised recovery requires its generation-bound hold".into(),
            ));
        }
        tx.commit()?;
        Ok(Some(HostResourceGrant {
            lease,
            ownership_token: token,
        }))
    }

    /// Acquire a bundle, waiting for resource contention or a busy SQLite writer. Other
    /// failures are returned immediately. The same request id is reused for
    /// every attempt so a successful acquire remains idempotent.
    pub fn acquire_with_wait<F>(
        &mut self,
        request: &HostResourceRequest,
        wait: std::time::Duration,
        mut on_conflict: F,
    ) -> Result<HostResourceGrant, HostResourceError>
    where
        F: FnMut(&str),
    {
        self.acquire_with_wait_inner(request, wait, false, |message, _queue| on_conflict(message))
    }

    /// A caller already holding a separate lease can renew it between
    /// attempts. A failed renewal withdraws the same waiter as a refusal.
    pub(crate) fn acquire_with_wait_checked(
        &mut self,
        request: &HostResourceRequest,
        wait: std::time::Duration,
        mut on_conflict: impl FnMut(&str) -> Result<(), HostResourceError>,
    ) -> Result<HostResourceGrant, HostResourceError> {
        self.acquire_with_wait_clocked(
            request,
            wait,
            false,
            |message, _| on_conflict(message),
            &mut now_ms,
        )
    }
}
