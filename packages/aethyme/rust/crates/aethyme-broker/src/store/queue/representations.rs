//! Session representations and pull request watch state.

use super::*;

impl BrokerStore {
    // ── Session representation ───────────────────────────────────────

    /// The recorded representation for one session head, if any.
    ///
    /// Keyed by head rather than by session: a session that commits further
    /// work after its pull request merged is not represented by that merge, and
    /// must not inherit its record.
    pub fn session_representation(
        &self,
        session_id: i64,
        session_head: &str,
    ) -> Result<Option<SessionRepresentation>, BrokerError> {
        self.conn
            .query_row(
                &format!(
                    "{SESSION_REPRESENTATION_SELECT} \
                     WHERE session_id = ?1 AND session_head = ?2"
                ),
                params![session_id, session_head],
                session_representation_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Record that a session head is represented on the default branch.
    ///
    /// Idempotent on `(session_id, session_head)`: recording the same landing
    /// twice is a no-op rather than an error, so a retried merge hook or a
    /// re-run scan does not fail.
    pub fn record_session_representation(
        &mut self,
        record: &NewSessionRepresentation,
    ) -> Result<SessionRepresentation, BrokerError> {
        self.conn.execute(
            "INSERT INTO session_representations (
                 session_id, session_head, representing_commit, representing_ref,
                 discovery, pr_number, paths_json, evidence, created_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(session_id, session_head) DO UPDATE SET
                 representing_commit = excluded.representing_commit,
                 representing_ref = excluded.representing_ref,
                 discovery = excluded.discovery,
                 pr_number = excluded.pr_number,
                 paths_json = excluded.paths_json,
                 evidence = excluded.evidence",
            params![
                record.session_id,
                record.session_head,
                record.representing_commit,
                record.representing_ref,
                record.discovery.as_str(),
                record.pr_number,
                record.paths_json,
                record.evidence,
                now_ms(),
            ],
        )?;
        Ok(self
            .session_representation(record.session_id, &record.session_head)?
            .expect("representation just written"))
    }

    // ── PR watch state ───────────────────────────────────────────────

    /// Fetch the durable cursor for one PR follow-up watch.
    pub fn pr_watch_state(
        &self,
        target_branch: &str,
        pr_number: i64,
    ) -> Result<Option<PrWatchState>, BrokerError> {
        self.conn
            .query_row(
                &format!("{PR_WATCH_SELECT} WHERE target_branch = ?1 AND pr_number = ?2"),
                params![target_branch, pr_number],
                pr_watch_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Insert or update one PR follow-up cursor.
    pub fn upsert_pr_watch_state(
        &mut self,
        state: &NewPrWatchState,
    ) -> Result<PrWatchState, BrokerError> {
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO pr_watch_state (
                 target_branch, pr_number, activity_fingerprint, marker,
                 last_dispatch_at, last_agent_session_id, updated_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(target_branch, pr_number) DO UPDATE SET
                 activity_fingerprint = excluded.activity_fingerprint,
                 marker = excluded.marker,
                 last_dispatch_at = excluded.last_dispatch_at,
                 last_agent_session_id = excluded.last_agent_session_id,
                 updated_at = excluded.updated_at",
            params![
                state.target_branch,
                state.pr_number,
                state.activity_fingerprint,
                state.marker,
                state.last_dispatch_at,
                state.last_agent_session_id,
                now,
            ],
        )?;
        Ok(self
            .pr_watch_state(&state.target_branch, state.pr_number)?
            .expect("upserted pr_watch_state row should be readable"))
    }
}
