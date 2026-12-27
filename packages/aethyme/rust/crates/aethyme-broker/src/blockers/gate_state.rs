//! Blockers from the gate cache and pidfiles.

use super::*;

impl Broker {
    pub(super) fn gate_cache_blockers(&self) -> Result<Vec<Blocker>, BrokerOpError> {
        let database = crate::broker_db_path(self.main_root())?;
        if !database.exists() {
            return Ok(Vec::new());
        }
        let conn = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(sqlite_error)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(sqlite_error)?;
        let mut stmt = conn
            .prepare(
                "SELECT r.gate_name, r.tree_hash, r.session_id, r.id
                 FROM gate_results r
                 JOIN sessions s ON s.id = r.session_id AND s.cleanup_state = 'open'
                 WHERE r.status = 'fail' AND r.failure_class = 'test_failure'
                   AND r.cleared_at IS NULL
                   AND NOT EXISTS (
                       SELECT 1 FROM gate_results p
                       WHERE p.gate_name = r.gate_name AND p.tree_hash = r.tree_hash
                         AND p.definition_hash = r.definition_hash AND p.id > r.id
                         AND p.cleared_at IS NULL
                         AND (p.status = 'pass'
                              OR (p.status = 'fail' AND p.failure_class = 'test_failure'))
                   )
                 ORDER BY r.id DESC LIMIT ?1",
            )
            .map_err(sqlite_error)?;
        let rows = stmt
            .query_map([GATE_CACHE_LIMIT], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })
            .map_err(sqlite_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_error)?;
        let mut found: Vec<Blocker> = Vec::new();
        for (gate, tree, session_id) in rows {
            let id = format!("gatecache:{gate}@{tree}");
            if found.iter().any(|blocker| blocker.id == id) {
                continue;
            }
            found.push(Blocker {
                clear: format!(
                    "{UNBLOCK} {} --reason \"<why this verdict was not the code's fault>\"",
                    shell_quote(&id)
                ),
                id,
                kind: BlockerKind::GateCache,
                scope: BlockerScope::Repo,
                cause: format!(
                    "gate {gate} has a cached failing verdict for tree {}; every run on that \
                     tree reuses it without executing the gate. Invalidate it only when the \
                     failure came from the host, not the code",
                    short(&tree)
                ),
                session_id,
                safe_to_clear_automatically: false,
                inspect: None,
            });
        }
        Ok(found)
    }

    pub(super) fn pidfile_blockers(&self) -> Vec<Blocker> {
        let mut found = Vec::new();
        for pidfile in gate_pidfiles(self.main_root()) {
            if pidfile.pid.is_some_and(process_alive) {
                continue;
            }
            found.push(Blocker {
                id: format!("pidfile:{}-{}", pidfile.session_id, pidfile.gate),
                kind: BlockerKind::Pidfile,
                scope: BlockerScope::Repo,
                cause: format!(
                    "gate {} pidfile names {}, which is no longer running; cancellation would \
                     signal whatever process now holds that id",
                    pidfile.gate,
                    pidfile
                        .pid
                        .map_or_else(|| "no readable pid".to_string(), |pid| format!("pid {pid}")),
                ),
                session_id: Some(pidfile.session_id),
                clear: format!(
                    "{UNBLOCK} {}",
                    shell_quote(&format!("pidfile:{}-{}", pidfile.session_id, pidfile.gate))
                ),
                safe_to_clear_automatically: true,
                inspect: None,
            });
        }
        found
    }
}
