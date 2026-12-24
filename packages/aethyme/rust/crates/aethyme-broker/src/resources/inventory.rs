//! Listing leases.

use super::*;

impl HostResourceCoordinator {
    /// Read-only inventory; expired active rows render as quarantined.
    pub fn list(
        &self,
        include_released: bool,
    ) -> Result<Vec<HostResourceLease>, HostResourceError> {
        let sql = Self::inventory_sql(include_released);
        let mut stmt = self.conn.prepare(sql)?;
        let ids = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut leases = Vec::new();
        for id in ids {
            let Some(mut lease) = load_lease(&self.conn, "lease_id", &id)? else {
                continue;
            };
            if lease.state == HostLeaseState::Active && lease.expires_at <= now_ms() {
                lease.state = HostLeaseState::Quarantined;
            }
            leases.push(lease);
        }
        Ok(leases)
    }

    /// Read only leases that are quarantined now, for blocker advice.
    ///
    /// The general inventory remains `list`; this narrower path uses the
    /// state index instead of walking released history in generation order.
    pub(crate) fn quarantined_leases(&self) -> Result<Vec<HostResourceLease>, HostResourceError> {
        self.quarantined_leases_at(now_ms())
    }

    pub(super) fn quarantined_leases_at(
        &self,
        now: i64,
    ) -> Result<Vec<HostResourceLease>, HostResourceError> {
        let mut stmt = self.conn.prepare(Self::inventory_sql(false))?;
        let ids = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut leases = Vec::new();
        for id in ids {
            let Some(mut lease) = load_lease(&self.conn, "lease_id", &id)? else {
                continue;
            };
            match lease.state {
                HostLeaseState::Quarantined => leases.push(lease),
                HostLeaseState::Active if lease.expires_at <= now => {
                    lease.state = HostLeaseState::Quarantined;
                    leases.push(lease);
                }
                HostLeaseState::Active | HostLeaseState::Released => {}
            }
        }
        Ok(leases)
    }

    /// Read active leases with a caller-owned time and count bound. `None`
    /// means the inventory is incomplete and must not be interpreted as an
    /// empty or complete lease set.
    pub(crate) fn list_until(
        &self,
        include_released: bool,
        entry_budget: usize,
        mut expired: impl FnMut() -> bool,
    ) -> Result<Option<Vec<HostResourceLease>>, HostResourceError> {
        let sql = Self::inventory_sql(include_released);
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query([])?;
        let mut leases = Vec::new();
        let mut rows_seen = 0_usize;
        loop {
            if expired() {
                return Ok(None);
            }
            let Some(row) = rows.next()? else {
                break;
            };
            if rows_seen >= entry_budget {
                return Ok(None);
            }
            rows_seen = rows_seen.saturating_add(1);
            let id = row.get::<_, String>(0)?;
            if let Some(mut lease) = load_lease(&self.conn, "lease_id", &id)? {
                if lease.state == HostLeaseState::Active && lease.expires_at <= now_ms() {
                    lease.state = HostLeaseState::Quarantined;
                }
                leases.push(lease);
            }
        }
        if expired() {
            Ok(None)
        } else {
            Ok(Some(leases))
        }
    }
}
