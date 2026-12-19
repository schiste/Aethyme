//! Reuse the peer-view session/expiry check without loading peer data or scanning Git.
use super::{BrokerError, BrokerStore, open::SESSION_OWN_LIVE_LEASE_PATHS_SQL};
impl BrokerStore {
    pub(crate) fn knowledge_scope_paths(
        &self,
        session: i64,
        now: i64,
    ) -> Result<Vec<String>, BrokerError> {
        let sql = format!("{SESSION_OWN_LIVE_LEASE_PATHS_SQL} LIMIT 3");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([session, now], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}

#[cfg(test)]
#[test]
fn own_live_paths_only() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE sessions (id INTEGER, status TEXT);
    CREATE TABLE leases (session_id INTEGER,path TEXT,released_at INTEGER, expires_at INTEGER);
    INSERT INTO sessions VALUES (1,'active'),(2,'active'),(3,'closed');
    INSERT INTO leases VALUES (1,'visible',NULL,NULL),(1,'expired',NULL,10),(1,'released',5,NULL),(2,'peer',NULL,NULL),(3,'closed',NULL,NULL);").unwrap();
    let mut stmt = db.prepare(SESSION_OWN_LIVE_LEASE_PATHS_SQL).unwrap();
    let paths = |id: i64, stmt: &mut rusqlite::Statement<'_>| {
        stmt.query_map([id, 10], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(paths(1, &mut stmt), vec!["visible"]);
    assert!(paths(3, &mut stmt).is_empty());
}
