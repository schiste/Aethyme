//! Overlap with peer sessions.

use super::*;

impl BrokerStore {
    /// Recorded peer leases overlapping this session's live leases.
    /// Only while this session is live; otherwise nothing overlaps.
    /// These are advisory observations, not a fresh worktree inspection.
    ///
    /// Two leases overlap when their paths are equal, or one is a directory
    /// lease (ending in `/`) that is a prefix of the other. Rows are distinct
    /// and ordered by peer session, own path, peer path.
    ///
    /// Each own path is looked up through the live-lease path index: its exact
    /// path, every directory prefix of it ending in `/` (a peer directory
    /// lease covering it) and, for a directory lease, the half-open range of
    /// paths it prefixes. Joining every live lease against every own lease
    /// instead scanned all live leases of the repository on each call, which
    /// on a repository with thousands of live leases cost most of a session
    /// status view.
    pub(crate) fn session_peer_lease_overlaps(
        &self,
        session_id: i64,
        now: i64,
    ) -> Result<Vec<(i64, String, String)>, BrokerError> {
        let mine = {
            let _span = crate::phase_telemetry::span("peer_view_own_leases");
            let mut stmt = self.conn.prepare(SESSION_OWN_LIVE_LEASE_PATHS_SQL)?;
            let rows = stmt.query_map(rusqlite::params![session_id, now], |row| row.get(0))?;
            rows.collect::<Result<Vec<String>, _>>()?
        };
        let _span = crate::phase_telemetry::span("peer_view_lease_overlaps");
        let mut exact = self.conn.prepare(PEER_LIVE_LEASES_AT_PATH_SQL)?;
        let mut range = self.conn.prepare(PEER_LIVE_LEASES_IN_PATH_RANGE_SQL)?;
        let mut overlaps = std::collections::BTreeSet::new();
        fn collect(
            statement: &mut rusqlite::Statement<'_>,
            params: impl rusqlite::Params,
            own: &str,
            overlaps: &mut std::collections::BTreeSet<(i64, String, String)>,
        ) -> Result<(), BrokerError> {
            let rows = statement.query_map(params, |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (peer_id, peer_path) = row?;
                overlaps.insert((peer_id, own.to_string(), peer_path));
            }
            Ok(())
        }
        for own in &mine {
            // The same path.
            collect(
                &mut exact,
                rusqlite::params![own, session_id, now],
                own,
                &mut overlaps,
            )?;
            // Peer directory leases that prefix this path (the whole path
            // too, when it is itself a directory lease; the set drops the
            // repeat).
            for (index, byte) in own.bytes().enumerate() {
                if byte == b'/' {
                    collect(
                        &mut exact,
                        rusqlite::params![&own[..=index], session_id, now],
                        own,
                        &mut overlaps,
                    )?;
                }
            }
            // Peer leases this directory lease prefixes: every path starting
            // with `dir/` sorts in [`dir/`, `dir0`), because `0` follows `/`,
            // and nothing else does.
            if let Some(directory) = own.strip_suffix('/') {
                collect(
                    &mut range,
                    rusqlite::params![own, format!("{directory}0"), session_id, now],
                    own,
                    &mut overlaps,
                )?;
            }
        }
        Ok(overlaps.into_iter().collect())
    }

    /// Declared peer scopes matching a scope of this session.
    pub(crate) fn session_peer_scopes(
        &self,
        session_id: i64,
    ) -> Result<Vec<(i64, String, String)>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT peer.session_id, mine.kind, mine.value
             FROM session_scopes mine JOIN session_scopes peer
               ON peer.kind = mine.kind AND peer.value = mine.value AND peer.session_id <> mine.session_id
             JOIN sessions peer_session ON peer_session.id = peer.session_id
             JOIN sessions own_session ON own_session.id = mine.session_id
             WHERE mine.session_id = ?1 AND mine.released_at IS NULL AND peer.released_at IS NULL
               AND own_session.status IN ('active', 'idle', 'stale')
               AND peer_session.status IN ('active', 'idle', 'stale')
             ORDER BY peer.session_id, mine.kind, mine.value"
        )?;
        let rows = stmt.query_map([session_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Live leases held by sessions named in this session's release requests.
    pub(crate) fn active_leases_for_release_session(
        &self,
        session_id: i64,
        now: i64,
    ) -> Result<Vec<Lease>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{LEASE_SELECT} WHERE released_at IS NULL
               AND (expires_at IS NULL OR expires_at > ?1)
               AND session_id IN (SELECT id FROM sessions WHERE status IN ('active', 'idle', 'stale'))
               AND session_id IN (
                   SELECT CASE WHEN json_valid(payload_json)
                       THEN json_extract(payload_json, '$.holder_session_id') END
                   FROM events WHERE kind = ?2 AND CASE WHEN json_valid(payload_json)
                       THEN json_extract(payload_json, '$.requester_session_id') = ?3
                         OR json_extract(payload_json, '$.holder_session_id') = ?3
                       ELSE 0 END
               ) ORDER BY id"
        ))?;
        let rows = stmt.query_map(
            rusqlite::params![now, crate::events::LEASE_RELEASE_REQUESTED, session_id],
            lease_from_row,
        )?;
        let mut leases = Vec::new();
        for row in rows {
            leases.push(row??);
        }
        Ok(leases)
    }

    /// Every lease row recorded for one session, regardless of session or
    /// lease state — introspection for tests and doctor-style audits.
    pub fn session_leases(&self, session_id: i64) -> Result<Vec<Lease>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare(&format!("{LEASE_SELECT} WHERE session_id = ?1 ORDER BY id"))?;
        let rows = stmt.query_map([session_id], lease_from_row)?;
        let mut leases = Vec::new();
        for row in rows {
            leases.push(row??);
        }
        Ok(leases)
    }
}
