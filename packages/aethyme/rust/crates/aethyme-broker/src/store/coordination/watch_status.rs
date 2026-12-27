//! A session's watch and its status.

use super::*;

impl BrokerStore {
    /// Latest watch for one session, preferring one still being observed.
    pub fn session_pull_request_watch(
        &self,
        session_id: i64,
    ) -> Result<Option<PullRequestWatch>, BrokerError> {
        self.conn.query_row(
            &(PULL_REQUEST_WATCH_SELECT.to_owned() +
                " WHERE session_id = ?1 ORDER BY CASE WHEN status IN ('active', 'paused') THEN 0 ELSE 1 END, id DESC LIMIT 1"),
            [session_id], pull_request_watch_from_row,
        ).optional()?.transpose()
    }

    pub fn update_pull_request_watch_status(
        &mut self,
        id: i64,
        status: PullRequestWatchStatus,
        now: i64,
        last_error_code: Option<&str>,
    ) -> Result<PullRequestWatch, BrokerError> {
        let current = self
            .pull_request_watch(id)?
            .ok_or(BrokerError::InvalidEnumValue {
                field: "pull_request_watch.id",
                value: id.to_string(),
            })?;
        let next_poll_at = (status == PullRequestWatchStatus::Active)
            .then_some(now + current.poll_interval_seconds as i64 * 1_000);
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE pull_request_watches
             SET status = ?2, next_poll_at = ?3, last_error_code = ?4, updated_at = ?5
             WHERE id = ?1",
            params![id, status.as_str(), next_poll_at, last_error_code, now],
        )?;
        let payload = serde_json::json!({ "watch_id": id, "status": status }).to_string();
        insert_event(
            &tx,
            now,
            "pr_watch.status_changed",
            Some(current.session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        self.pull_request_watch(id)?
            .ok_or(BrokerError::InvalidEnumValue {
                field: "pull_request_watch.id",
                value: id.to_string(),
            })
    }
}
