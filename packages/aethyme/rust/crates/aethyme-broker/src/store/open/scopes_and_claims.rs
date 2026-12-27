//! Session scopes and ownership claims.

use super::*;

impl BrokerStore {
    /// Live leases across all live sessions: unreleased, unexpired, and
    /// belonging to a session that is not cleaned/exited. Overlap detection
    /// (Phase 3) is computed over this set.
    /// Record the targets a session says it will work on.
    ///
    /// Idempotent per (session, kind, value): re-recording a target keeps the
    /// first row and upgrades its operation when the new one is stated, so a
    /// derived `unknown` never overwrites an operator's declaration.
    pub fn record_session_scopes(
        &mut self,
        session_id: i64,
        scopes: &[(
            crate::ScopeKind,
            String,
            crate::ScopeOperation,
            crate::ScopeSource,
        )],
    ) -> Result<usize, BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let mut written = 0usize;
        for (kind, value, operation, source) in scopes {
            written += tx.execute(
                "INSERT INTO session_scopes
                     (session_id, kind, value, operation, source, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (session_id, kind, value) DO UPDATE SET
                     operation = CASE
                         WHEN excluded.operation = 'unknown' THEN session_scopes.operation
                         ELSE excluded.operation
                     END,
                     source = CASE
                         WHEN excluded.operation = 'unknown' THEN session_scopes.source
                         ELSE excluded.source
                     END,
                     released_at = NULL",
                rusqlite::params![
                    session_id,
                    kind.as_str(),
                    value,
                    operation.as_str(),
                    source.as_str(),
                    now
                ],
            )?;
        }
        tx.commit()?;
        Ok(written)
    }

    /// Declared scopes for every session that is still live.
    ///
    /// Scoped to live sessions by the same allow-list `active_leases` uses.
    /// A finished session's declaration is history, not a claim on anything,
    /// and an allow-list keeps a status added later out until someone decides
    /// it belongs -- a deny-list would silently admit it.
    pub fn active_session_scopes(&self) -> Result<Vec<crate::SessionScope>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.session_id, s.kind, s.value, s.operation, s.source,
                    s.created_at, s.released_at
               FROM session_scopes s
               JOIN sessions ON sessions.id = s.session_id
              WHERE s.released_at IS NULL
                AND sessions.status IN ('active', 'idle', 'stale')
              ORDER BY s.kind, s.value, s.session_id",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(crate::SessionScope {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    kind: crate::ScopeKind::parse(&row.get::<_, String>(2)?)
                        .unwrap_or(crate::ScopeKind::Symbol),
                    value: row.get(3)?,
                    operation: crate::ScopeOperation::parse(&row.get::<_, String>(4)?)
                        .unwrap_or(crate::ScopeOperation::Unknown),
                    source: crate::ScopeSource::parse(&row.get::<_, String>(5)?)
                        .unwrap_or(crate::ScopeSource::Derived),
                    created_at: row.get(6)?,
                    released_at: row.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Open ownership claims whose holder is still a live session, by name.
    ///
    /// The same allow-list as [`Self::active_session_scopes`]: a finished
    /// session's claim is history and stops counting when the session closes,
    /// without a write on the finish path.
    pub fn active_ownership_claims(&self) -> Result<Vec<crate::OwnershipClaim>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.name, c.session_id, c.purpose, c.claimed_at,
                    c.taken_over_from
               FROM ownership_claims c
               JOIN sessions ON sessions.id = c.session_id
              WHERE c.released_at IS NULL
                AND sessions.status IN ('active', 'idle', 'stale')
              ORDER BY c.name",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(crate::OwnershipClaim {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    session_id: row.get(2)?,
                    purpose: row.get(3)?,
                    claimed_at: row.get(4)?,
                    taken_over_from: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Record `session_id` as the holder of `name`.
    ///
    /// In one transaction: close the open row of a holder that is no longer
    /// live, or of `replacing` (a takeover the caller already judged safe),
    /// then insert. A live holder the caller did not name survives the update,
    /// so the insert hits the one-open-claim index and the claim fails rather
    /// than silently taking a name someone else just took.
    pub fn take_ownership_claim(
        &mut self,
        name: &str,
        session_id: i64,
        purpose: &str,
        replacing: Option<i64>,
        at_ms: i64,
    ) -> Result<bool, BrokerError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE ownership_claims
                SET released_at = ?2,
                    released_reason = CASE WHEN session_id = ?3 THEN 'taken_over'
                                           ELSE 'holder_closed' END
              WHERE name = ?1 AND released_at IS NULL AND session_id != ?4
                AND (session_id = ?3 OR session_id NOT IN
                     (SELECT id FROM sessions WHERE status IN ('active', 'idle', 'stale')))",
            rusqlite::params![name, at_ms, replacing, session_id],
        )?;
        let updated = tx.execute(
            "UPDATE ownership_claims SET purpose = ?3
              WHERE name = ?1 AND session_id = ?2 AND released_at IS NULL",
            rusqlite::params![name, session_id, purpose],
        )?;
        let inserted = if updated == 0 {
            match tx.execute(
                "INSERT INTO ownership_claims
                     (name, session_id, purpose, claimed_at, taken_over_from)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![name, session_id, purpose, at_ms, replacing],
            ) {
                Ok(_) => true,
                Err(rusqlite::Error::SqliteFailure(error, _))
                    if error.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    return Ok(false);
                }
                Err(error) => return Err(error.into()),
            }
        } else {
            false
        };
        tx.commit()?;
        Ok(inserted || updated > 0)
    }
}
