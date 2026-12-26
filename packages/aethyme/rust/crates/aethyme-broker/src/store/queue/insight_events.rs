//! Apply the report window before loading any event payloads.

use super::*;

impl BrokerStore {
    pub(crate) fn insight_events(
        &self,
        prefix: &str,
        since: i64,
        until: i64,
    ) -> Result<Vec<Event>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events WHERE id > 0 AND ts >= ?1 AND ts < ?2 AND kind LIKE ?3 || '%'
             ORDER BY id",
        )?;
        let rows = stmt.query_map(params![since, until, prefix], event_from_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn insight_cache_misses(&self, since: i64, until: i64) -> Result<u64, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM events
             WHERE id > 0 AND ts >= ?1 AND ts < ?2 AND kind LIKE ?3 || '%'",
            params![since, until, crate::events::GATE_CACHE_MISSED],
            |row| row.get(0),
        )?)
    }
}

#[test]
fn insight_events_match_legacy_window_and_skip_unneeded_payloads() {
    let dir = tempfile::tempdir().unwrap();
    let store = BrokerStore::open(&dir.path().join("broker.db")).unwrap();
    let prefix = crate::events::GATE_CACHE_MISSED;
    for (ts, kind) in [
        (9, prefix),
        (19, prefix),
        (10, prefix),
        (20, prefix),
        (12, "other"),
    ] {
        store.conn.execute(
            "INSERT INTO events (schema_version, ts, kind, payload_json) VALUES (1, ?1, ?2, '{}')",
            params![ts, kind],
        ).unwrap();
    }
    let expected: Vec<_> = store
        .events_after_filtered(0, i64::MAX, Some(prefix))
        .unwrap()
        .into_iter()
        .filter(|event| (10..20).contains(&event.ts))
        .map(|event| event.id)
        .collect();
    let actual = store.insight_events(prefix, 10, 20).unwrap();
    assert_eq!(
        actual.iter().map(|event| event.id).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(actual.len(), 2);

    // Counting misses must work even when the payload column cannot be read.
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    store
        .conn
        .authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Read {
                column_name: "payload_json",
                ..
            } => Authorization::Deny,
            _ => Authorization::Allow,
        }));
    assert!(store.insight_events(prefix, 10, 20).is_err());
    assert_eq!(store.insight_cache_misses(10, 20).unwrap(), 2);
    assert_eq!(store.insight_cache_misses(10, 10).unwrap(), 0);
    assert_eq!(store.insight_cache_misses(0, i64::MAX).unwrap(), 4);
}
