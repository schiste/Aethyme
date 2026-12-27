//! Adjust timestamps and count activity for fixtures.

use super::*;

impl BrokerStore {
    // ── test-only fixtures ────────────────────────────────────────────
    //
    // These exist because the insights tests need scenarios the production
    // path cannot produce: an event stamped in the past, a session created at a
    // chosen instant. `append_event` is deliberately now-only — there is no
    // production reason to backdate an event, and adding a timestamp parameter
    // for tests would make backdating reachable from production. So the tests
    // write the row through the real API and correct it here, in one place,
    // rather than growing a general capability.

    /// Backdate one event row. `#[doc(hidden)]`: reachable from integration
    /// tests, not part of the broker's API.
    #[doc(hidden)]
    pub fn set_event_timestamp_for_test(&mut self, id: i64, ts: i64) {
        self.conn
            .execute("UPDATE events SET ts = ?2 WHERE id = ?1", params![id, ts])
            .expect("event row exists");
    }

    /// Backdate one session's `created_at`, so a funnel scenario's window is
    /// anchored where the test means it to be.
    #[doc(hidden)]
    pub fn set_session_created_at_for_test(&mut self, id: i64, created_at: i64) {
        self.conn
            .execute(
                "UPDATE sessions SET created_at = ?2 WHERE id = ?1",
                params![id, created_at],
            )
            .expect("session row exists");
    }

    /// How many activity intervals a session has, optionally only the open one.
    #[doc(hidden)]
    pub fn count_session_activity_for_test(&self, session_id: i64, open_only: bool) -> i64 {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM session_activity
                 WHERE session_id = ?1 AND (?2 = 0 OR ended_at IS NULL)",
                params![session_id, i64::from(open_only)],
                |row| row.get(0),
            )
            .expect("activity query")
    }
}
