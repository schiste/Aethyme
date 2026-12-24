//! Create and read pull request watches.

use super::*;

impl BrokerStore {
    // ── pull request watches ────────────────────────────────────────

    pub fn insert_pull_request_watch(
        &mut self,
        watch: &NewPullRequestWatch,
    ) -> Result<PullRequestWatch, BrokerError> {
        let event_kinds_json = serde_json::to_string(&watch.event_kinds)
            .expect("serializing pull request event kinds cannot fail");
        let tx = self.conn.transaction()?;
        match tx.execute(
            "INSERT INTO pull_request_watches (
                 session_id, provider, canonical_repository, display_repository,
                 pr_number, target_branch, head_sha, is_draft, status,
                 event_kinds_json, poll_interval_seconds, cursor_digest,
                 next_poll_at, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'active', ?9, ?10, ?11, ?12, ?13, ?13)",
            params![
                watch.session_id,
                watch.provider,
                watch.canonical_repository,
                watch.display_repository,
                watch.pr_number,
                watch.target_branch,
                watch.head_sha,
                watch.is_draft,
                event_kinds_json,
                watch.poll_interval_seconds as i64,
                watch.cursor_digest,
                watch.now_ms + watch.poll_interval_seconds as i64 * 1_000,
                watch.now_ms,
            ],
        ) {
            Ok(_) => {}
            Err(error)
                if error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) =>
            {
                return Err(BrokerError::PullRequestWatchIdentityConflict {
                    repository: watch.canonical_repository.clone(),
                    pr_number: watch.pr_number,
                });
            }
            Err(error) => return Err(error.into()),
        }
        let id = tx.last_insert_rowid();
        for activity in &watch.baseline_activities {
            upsert_pull_request_activity(&tx, id, activity, watch.now_ms)?;
        }
        let payload = serde_json::json!({
            "watch_id": id,
            "repository": watch.canonical_repository,
            "pr_number": watch.pr_number,
            "provider": watch.provider,
        })
        .to_string();
        insert_event(
            &tx,
            watch.now_ms,
            "pr_watch.started",
            Some(watch.session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        self.pull_request_watch(id)?
            .ok_or(BrokerError::InvalidEnumValue {
                field: "pull_request_watch.id",
                value: id.to_string(),
            })
    }

    /// Indexed lookup without scanning historical sessions or watches.
    pub(crate) fn live_pull_request_watch_for_identity(
        &self,
        canonical_repository: &str,
        pr_number: i64,
    ) -> Result<Option<PullRequestWatch>, BrokerError> {
        self.conn
            .query_row(
                &(PULL_REQUEST_WATCH_SELECT.to_owned()
                    + " WHERE provider = 'github' AND canonical_repository = ?1 \
                   AND pr_number = ?2 AND status IN ('active', 'paused')"),
                params![canonical_repository, pr_number],
                pull_request_watch_from_row,
            )
            .optional()?
            .transpose()
    }

    pub fn pull_request_watch(&self, id: i64) -> Result<Option<PullRequestWatch>, BrokerError> {
        self.conn
            .query_row(
                &(PULL_REQUEST_WATCH_SELECT.to_owned() + " WHERE id = ?1"),
                [id],
                pull_request_watch_from_row,
            )
            .optional()?
            .transpose()
    }

    pub fn pull_request_watches(
        &self,
        include_terminal: bool,
    ) -> Result<Vec<PullRequestWatch>, BrokerError> {
        let sql = if include_terminal {
            PULL_REQUEST_WATCH_SELECT.to_owned() + " ORDER BY id DESC"
        } else {
            PULL_REQUEST_WATCH_SELECT.to_owned()
                + " WHERE status IN ('active', 'paused') ORDER BY id DESC"
        };
        let mut statement = self.conn.prepare(&sql)?;
        statement
            .query_map([], pull_request_watch_from_row)?
            .map(|row| row?)
            .collect()
    }
}
