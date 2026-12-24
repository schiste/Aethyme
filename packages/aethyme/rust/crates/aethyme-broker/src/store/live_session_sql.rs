//! The session reads a hook makes. They must not grow with the sessions ever
//! cleaned, so each names the open ones in a way SQLite can index.

/// Which rows [`BrokerStore::live_sessions`] reads. `+id` keeps the ordering
/// from steering SQLite to the rowid, so it reads the partial index of open
/// sessions (`sessions_live_worktree`) instead of every session ever cleaned.
pub(super) const LIVE_SESSIONS_TAIL: &str = "WHERE status <> 'cleaned' ORDER BY +id";

/// Live sessions from before repository contracts, read on every writable open.
pub(super) const MISSING_CONTRACT_TAIL: &str =
    "WHERE status <> 'cleaned' AND deployment_state_digest IS NULL ORDER BY +id";

/// The second `status` term is what lets SQLite use the partial index.
pub(super) const STALE_SESSION_COUNT_SQL: &str = "SELECT COUNT(*) FROM sessions
     WHERE status = 'stale' AND status <> 'cleaned' AND id IS NOT ?1";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::BrokerStore;

    #[test]
    fn open_session_reads_use_the_partial_index_of_open_sessions() {
        let directory = tempfile::tempdir().unwrap();
        let store = BrokerStore::open(&directory.path().join("broker.db")).unwrap();
        for sql in [
            format!("SELECT * FROM sessions {LIVE_SESSIONS_TAIL}"),
            format!("SELECT * FROM sessions {MISSING_CONTRACT_TAIL}"),
            STALE_SESSION_COUNT_SQL.replace("?1", "NULL"),
            "SELECT id, worktree_path FROM sessions WHERE status <> 'cleaned'".to_string(),
        ] {
            let mut statement = store
                .connection()
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap();
            let plan: Vec<String> = statement
                .query_map([], |row| row.get(3))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert!(
                plan.iter()
                    .any(|step| step.contains("sessions_live_worktree")),
                "{sql}: {plan:?}"
            );
        }
    }
}
