use super::*;

/// The fields needed to identify the owner of a quarantined resource lease.
pub(crate) struct ResourceOwnerRow {
    pub(crate) id: i64,
    pub(crate) worktree_path: String,
    pub(crate) status: SessionStatus,
}

impl BrokerStore {
    /// Keep the live-before-cleaned ordering of `live_sessions` followed by
    /// `cleaned_sessions` without decoding every full session record.
    pub(crate) fn resource_owner_rows(&self) -> Result<Vec<ResourceOwnerRow>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, worktree_path, status, cleanup_state FROM sessions
             ORDER BY status = 'cleaned', id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut owners = Vec::new();
        for row in rows {
            let (id, worktree_path, stored_status, cleanup_state) = row?;
            let status = match SessionCleanupState::parse(&cleanup_state)? {
                SessionCleanupState::Closed => SessionStatus::Closed,
                SessionCleanupState::Cleaned => SessionStatus::Cleaned,
                SessionCleanupState::Open => SessionStatus::parse(&stored_status)?,
            };
            owners.push(ResourceOwnerRow {
                id,
                worktree_path,
                status,
            });
        }
        Ok(owners)
    }
}
