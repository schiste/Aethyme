//! List coordinated operations and their history.

use super::*;

/// The operation facts needed to keep unresolved external outcomes blocked by GC.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GcUnresolvedOperation {
    pub id: i64,
    pub created_at: i64,
}

impl BrokerStore {
    /// Find the repository journal row linked to a host-wide operation id.
    pub fn coordinated_operation_id_for_host_operation(
        &self,
        host_operation_id: &str,
    ) -> Result<Option<i64>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id FROM coordinated_operations WHERE host_operation_id = ?1",
                [host_operation_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    /// Read only the facts GC uses, without decoding historical operation payloads.
    /// Parse every status so an unknown stored state cannot silently lose a blocker.
    pub(crate) fn gc_unresolved_operations(
        &self,
    ) -> Result<Vec<GcUnresolvedOperation>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, status, created_at FROM coordinated_operations ORDER BY id")?;
        let mut rows = stmt.query([])?;
        let mut unresolved = Vec::new();
        while let Some(row) = rows.next()? {
            let status: String = row.get(1)?;
            if matches!(
                OperationStatus::parse(&status)?,
                OperationStatus::Prepared
                    | OperationStatus::Running
                    | OperationStatus::OutcomeUnknown
            ) {
                unresolved.push(GcUnresolvedOperation {
                    id: row.get(0)?,
                    created_at: row.get(2)?,
                });
            }
        }
        Ok(unresolved)
    }

    pub fn coordinated_operations(&self) -> Result<Vec<CoordinatedOperation>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, provider, repository, scope, effect,
                    status, authorization_reason, command_json, pid,
                    exit_code, details_json,
                    created_at, updated_at, finished_at,
                    host_operation_id, identity_provenance, agent_provenance_json
             FROM coordinated_operations ORDER BY id",
        )?;
        let rows = stmt.query_map([], coordinated_operation_from_row)?;
        let mut operations = Vec::new();
        for row in rows {
            operations.push(row??);
        }
        Ok(operations)
    }

    /// Query one stable newest-first page of coordinated-operation history.
    ///
    /// Every value is bound, while the SQL shape contains only broker-owned
    /// column predicates. `before_id` is exclusive so a caller can pass
    /// `next_before_id` directly without duplicates.
    pub fn operation_history(
        &self,
        query: &OperationHistoryQuery,
    ) -> Result<OperationHistoryPage, BrokerError> {
        if query.limit == 0 || query.limit > MAX_OPERATION_HISTORY_LIMIT {
            return Err(BrokerError::InvalidOperationHistoryLimit {
                limit: query.limit,
                maximum: MAX_OPERATION_HISTORY_LIMIT,
            });
        }

        let mut sql = String::from(
            "SELECT id, session_id, provider, repository, scope, effect,
                    status, authorization_reason, command_json, pid,
                    exit_code, details_json,
                    created_at, updated_at, finished_at,
                    host_operation_id, identity_provenance, agent_provenance_json
             FROM coordinated_operations",
        );
        // Only the first selector given may choose the index; a leading `+`
        // hides the others from the planner. Without it the bundled SQLite
        // (no `ANALYZE` data) chose the provider index for "this session's Git
        // operations" and read every Git row the repository ever recorded:
        // 1,033 MB and 8.4 s instead of 0.1 s on a 312,687-row history.
        let mut clauses = Vec::<String>::new();
        let mut values = Vec::<rusqlite::types::Value>::new();
        if let Some(before_id) = query.before_id {
            clauses.push("id < ?".into());
            values.push(before_id.into());
        }
        let selectors: [(&str, Option<rusqlite::types::Value>); 4] = [
            ("session_id", query.session_id.map(Into::into)),
            (
                "status",
                query.status.map(|status| status.as_str().to_owned().into()),
            ),
            ("repository", query.repository.clone().map(Into::into)),
            (
                "provider",
                query
                    .provider
                    .map(|provider| provider.as_str().to_owned().into()),
            ),
        ];
        let mut index_chosen = false;
        for (column, value) in selectors {
            let Some(value) = value else { continue };
            let hide = if index_chosen { "+" } else { "" };
            clauses.push(format!("{hide}{column} = ?"));
            values.push(value);
            index_chosen = true;
        }
        if !clauses.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&clauses.join(" AND "));
        }
        sql.push_str(" ORDER BY id DESC LIMIT ?");
        values.push((i64::from(query.limit) + 1).into());

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(values.iter()),
            coordinated_operation_from_row,
        )?;
        let mut operations = Vec::new();
        for row in rows {
            operations.push(row??);
        }
        let has_more = operations.len() > query.limit as usize;
        operations.truncate(query.limit as usize);
        let next_before_id = has_more
            .then(|| operations.last().map(|operation| operation.id))
            .flatten();
        Ok(OperationHistoryPage {
            operations,
            next_before_id,
        })
    }
}
