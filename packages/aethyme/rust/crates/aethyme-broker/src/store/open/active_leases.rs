//! Read active leases and release claims.

use super::*;

impl BrokerStore {
    /// Close `session_id`'s open claim on `name`; false when it held none.
    pub fn release_ownership_claim(
        &mut self,
        name: &str,
        session_id: i64,
        at_ms: i64,
    ) -> Result<bool, BrokerError> {
        let changed = self.conn.execute(
            "UPDATE ownership_claims SET released_at = ?3, released_reason = 'released'
              WHERE name = ?1 AND session_id = ?2 AND released_at IS NULL",
            rusqlite::params![name, session_id, at_ms],
        )?;
        Ok(changed > 0)
    }

    /// The most recent coordinated operation a session ran: when it last
    /// changed and the reason it was authorized with. "Last activity" for a
    /// release driver is its last push, merge or tag, which hook-driven
    /// activity does not always see.
    pub fn latest_coordinated_operation(
        &self,
        session_id: i64,
    ) -> Result<Option<(i64, Option<String>)>, BrokerError> {
        let row = self
            .conn
            .query_row(
                "SELECT updated_at, authorization_reason FROM coordinated_operations
                  WHERE session_id = ?1 ORDER BY id DESC LIMIT 1",
                [session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(row)
    }

    pub fn active_leases(&self) -> Result<Vec<Lease>, BrokerError> {
        self.active_leases_at(now_ms())
    }

    /// Live leases at one caller-supplied snapshot time. Read-only exports use
    /// this so lease state and conflict classification share one time boundary.
    pub fn active_leases_at(&self, now: i64) -> Result<Vec<Lease>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{LEASE_SELECT}
             WHERE released_at IS NULL
               AND (expires_at IS NULL OR expires_at > ?1)
               AND session_id IN
                   (SELECT id FROM sessions WHERE status IN ('active', 'idle', 'stale'))
             ORDER BY id"
        ))?;
        let rows = stmt.query_map([now], lease_from_row)?;
        let mut leases = Vec::new();
        for row in rows {
            leases.push(row??);
        }
        Ok(leases)
    }
}
