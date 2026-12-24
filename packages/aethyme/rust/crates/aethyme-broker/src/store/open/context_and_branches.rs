//! Update session context and read by branch.

use super::super::live_session_sql::LIVE_SESSIONS_TAIL;
use super::*;

impl BrokerStore {
    /// Record host-facing session identity without changing ownership or
    /// liveness. Values supplied by a later Chau7 snapshot replace stale
    /// values; omitted values preserve what registration already knew.
    pub fn update_session_context(
        &mut self,
        id: i64,
        context: &SessionContext,
    ) -> Result<Session, BrokerError> {
        if context.is_empty() {
            return self.session(id);
        }
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE sessions
             SET repository_name = COALESCE(?2, repository_name),
                 tab_name = CASE WHEN short_name IS NULL
                                 THEN COALESCE(?3, tab_name) ELSE tab_name END,
                 ai_provider = COALESCE(?4, ai_provider),
                 short_name = COALESCE(?5, short_name),
                 updated_at = ?6
             WHERE id = ?1",
            params![
                id,
                context.repository_name,
                context.tab_name,
                context.ai_provider,
                context.short_name,
                now,
            ],
        )?;
        if changed == 0 {
            return Err(BrokerError::SessionNotFound(id));
        }
        insert_session_context_event(&tx, id, context, now)?;
        tx.commit()?;
        self.session(id)
    }

    /// Every session, cleaned ones included, that ever worked on `branch`,
    /// newest first: owner resolution (#1238) maps a landed branch back to
    /// the sessions that produced it long after they finished.
    pub fn sessions_on_branch(&self, branch: &str) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE branch = ?1 ORDER BY id DESC"
        ))?;
        let rows = stmt.query_map([branch], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// [`Self::sessions_on_branch`] for every branch of `branches` in one
    /// table scan, each branch's sessions newest first. A branch no session
    /// ever worked on has no entry. The `sessions` table has no index on
    /// `branch`, so asking branch by branch scans it once per branch.
    pub(crate) fn sessions_on_branches(
        &self,
        branches: &std::collections::BTreeSet<&str>,
    ) -> Result<std::collections::BTreeMap<String, Vec<Session>>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare(&format!("{SESSION_SELECT} ORDER BY id DESC"))?;
        let mut rows = stmt.query([])?;
        let mut sessions = std::collections::BTreeMap::<String, Vec<Session>>::new();
        while let Some(row) = rows.next()? {
            // Of another branch's row only the branch name is read.
            let branch: String = row.get("branch")?;
            if branches.contains(branch.as_str()) {
                sessions
                    .entry(branch)
                    .or_default()
                    .push(session_from_row(row)??);
            }
        }
        Ok(sessions)
    }

    /// All sessions not yet cleaned, oldest first.
    pub fn live_sessions(&self) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare(&format!("{SESSION_SELECT} {LIVE_SESSIONS_TAIL}"))?;
        let rows = stmt.query_map([], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }
}
