//! Look up cohort groups by path and alias.

use super::*;

impl BrokerStore {
    pub(crate) fn cleanup_cohort_group_max_session_id(
        &self,
        namespace: &str,
    ) -> Result<i64, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(first_session_id), 0)
             FROM cleanup_cohort_scan_groups WHERE namespace = ?1",
            [namespace],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn cleanup_cohort_group_count(
        &self,
        namespace: &str,
        after_session_id: i64,
        through_session_id: i64,
    ) -> Result<usize, BrokerError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM cleanup_cohort_scan_groups
             WHERE namespace = ?1 AND first_session_id > ?2 AND first_session_id <= ?3",
            params![namespace, after_session_id, through_session_id],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    pub(crate) fn cleanup_cohort_sessions_for_path(
        &self,
        namespace: &str,
        canonical_path: &str,
    ) -> Result<(Vec<Session>, bool), BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{} WHERE id IN (
                 SELECT session_id FROM cleanup_cohort_scan_rows
                 WHERE namespace = ?1 AND canonical_path = ?2 AND cleanup_state = 'closed'
             ) ORDER BY id LIMIT 129",
            SESSION_SELECT
        ))?;
        let rows = stmt.query_map(params![namespace, canonical_path], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        let truncated = sessions.len() > 128;
        if truncated {
            sessions.pop();
        }
        Ok((sessions, truncated))
    }

    /// Return every cached row whose raw or canonical path can overlap one of
    /// the supplied candidate path ancestors. The caller must reject the
    /// snapshot if any row has unresolved path evidence.
    pub(crate) fn cleanup_cohort_alias_rows(
        &self,
        namespace: &str,
        path_ancestors: &[String],
        candidate_paths: &[String],
        git_dir: Option<&str>,
    ) -> Result<Vec<CleanupCohortIndexedRow>, BrokerError> {
        let mut rows = BTreeMap::<i64, CleanupCohortIndexedRow>::new();
        if !path_ancestors.is_empty() || !candidate_paths.is_empty() {
            let mut bind_values = Vec::<rusqlite::types::Value>::new();
            bind_values.push(namespace.to_owned().into());
            bind_values.extend(path_ancestors.iter().cloned().map(Into::into));
            let ancestor_placeholders = (2..=path_ancestors.len() + 1)
                .map(|index| format!("?{index}"))
                .collect::<Vec<_>>()
                .join(", ");
            let paths_start = path_ancestors.len() + 2;
            bind_values.extend(candidate_paths.iter().cloned().map(Into::into));
            let path_placeholders = (paths_start..paths_start + candidate_paths.len())
                .map(|index| format!("?{index}"))
                .collect::<Vec<_>>()
                .join(", ");
            let mut clauses = Vec::new();
            if !path_ancestors.is_empty() {
                clauses.push(format!(
                    "r.raw_path IN ({ancestor_placeholders}) OR r.canonical_path IN ({ancestor_placeholders})"
                ));
            }
            if !candidate_paths.is_empty() {
                clauses.push(format!(
                    "r.session_id IN (
                         SELECT session_id FROM cleanup_cohort_scan_path_ancestors
                         WHERE namespace = ?1 AND ancestor_path IN ({path_placeholders})
                     )"
                ));
            }
            let sql = format!(
                "SELECT DISTINCT r.session_id, r.raw_path, r.canonical_path, r.git_dir,
                                r.resolution_error, r.cleanup_state
                 FROM cleanup_cohort_scan_rows r
                 WHERE r.namespace = ?1 AND ({})",
                clauses.join(" OR ")
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let values = stmt.query_map(rusqlite::params_from_iter(bind_values), |row| {
                Ok(CleanupCohortIndexedRow {
                    session_id: row.get(0)?,
                    raw_path: row.get(1)?,
                    canonical_path: row.get(2)?,
                    git_dir: row.get(3)?,
                    resolution_error: row.get(4)?,
                    cleanup_state: row.get(5)?,
                })
            })?;
            for row in values {
                let row = row?;
                rows.insert(row.session_id, row);
            }
        }
        if let Some(git_dir) = git_dir {
            let mut stmt = self.conn.prepare(
                "SELECT session_id, raw_path, canonical_path, git_dir,
                        resolution_error, cleanup_state
                 FROM cleanup_cohort_scan_rows
                 WHERE namespace = ?1 AND git_dir = ?2",
            )?;
            let values = stmt.query_map(params![namespace, git_dir], |row| {
                Ok(CleanupCohortIndexedRow {
                    session_id: row.get(0)?,
                    raw_path: row.get(1)?,
                    canonical_path: row.get(2)?,
                    git_dir: row.get(3)?,
                    resolution_error: row.get(4)?,
                    cleanup_state: row.get(5)?,
                })
            })?;
            for row in values {
                let row = row?;
                rows.insert(row.session_id, row);
            }
        }
        Ok(rows.into_values().collect())
    }
}
