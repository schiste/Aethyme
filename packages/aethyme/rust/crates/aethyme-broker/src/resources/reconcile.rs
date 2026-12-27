//! Reconciling leases and dead holders.

use super::*;

impl HostResourceCoordinator {
    /// Reviewed crash recovery, fenced by the exact generation.
    pub fn reconcile(
        &mut self,
        lease_id: &str,
        confirmed: u64,
    ) -> Result<HostResourceLease, HostResourceError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        quarantine_reclaimable(&tx, now)?;
        let (actual, state): (i64, String) = tx
            .query_row(
                "SELECT generation,state FROM resource_leases WHERE lease_id=?1",
                [lease_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| HostResourceError::LeaseNotFound(lease_id.into()))?;
        if actual as u64 != confirmed {
            return Err(HostResourceError::GenerationMismatch {
                lease_id: lease_id.into(),
                confirmed,
                actual: actual as u64,
            });
        }
        if state != "quarantined" {
            return Err(HostResourceError::NotQuarantined {
                lease_id: lease_id.into(),
                state,
            });
        }
        tx.execute(
            "DELETE FROM resource_supervised_capacity_holds WHERE lease_id=?1 AND generation=?2",
            params![lease_id, confirmed as i64],
        )?;
        tx.execute("UPDATE resource_leases SET state='released',released_at=?2,updated_at=?2 WHERE lease_id=?1", params![lease_id,now])?;
        let lease = load_lease(&tx, "lease_id", lease_id)?
            .ok_or_else(|| HostResourceError::LeaseNotFound(lease_id.into()))?;
        tx.commit()?;
        Ok(lease)
    }

    /// [`Self::reconcile`] without a reviewer, for a lease whose recorded
    /// holder process no longer exists. `None` when the lease records no
    /// holder or the holder may still be alive: those keep the reviewed path.
    ///
    /// Only for callers whose resources tolerate an interrupted holder. The
    /// preparation cache does: package stores are written to survive an
    /// interrupted install, and the next preparation probes the cache for
    /// unfinished rotation before it shares it.
    pub(crate) fn reconcile_dead_holder(
        &mut self,
        lease_id: &str,
        confirmed: u64,
    ) -> Result<Option<HostResourceLease>, HostResourceError> {
        let holder: Option<i64> = self
            .conn
            .query_row(
                "SELECT holder_pid FROM resource_leases WHERE lease_id=?1 AND generation=?2",
                params![lease_id, confirmed as i64],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if !holder.is_some_and(holder_process_is_gone) {
            return Ok(None);
        }
        self.reconcile(lease_id, confirmed).map(Some)
    }

    pub(super) fn inventory_sql(include_released: bool) -> &'static str {
        if include_released {
            "SELECT lease_id FROM resource_leases ORDER BY generation"
        } else {
            // Name both retained states so SQLite can use the state index.
            "SELECT lease_id FROM resource_leases
             WHERE state IN ('active','quarantined')
             ORDER BY generation"
        }
    }
}
