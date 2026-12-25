//! Starting, reading and pausing repository watches.

use super::*;

impl Broker {
    /// Start watching every pull request of a repository for one session.
    ///
    /// Pull requests already open are recorded as seen, so they do not fire,
    /// unless `include_existing` asks for them.
    pub fn start_repository_watch(
        &mut self,
        session_id: i64,
        repository: &str,
        options: &RepositoryWatchOptions,
        provider: &dyn RepositoryWatchProvider,
        now_ms: i64,
    ) -> Result<RepositoryWatch, BrokerOpError> {
        let session = self.store().session(session_id)?;
        if session.status.is_closed() {
            return Err(
                PullRequestWatchError::Invalid(format!("session {session_id} is closed")).into(),
            );
        }
        if options.event_kinds.is_empty() {
            return Err(PullRequestWatchError::Invalid(
                "at least one repository event is required".into(),
            )
            .into());
        }
        if !(15..=3600).contains(&options.poll_interval_seconds) {
            return Err(PullRequestWatchError::Invalid(
                "poll interval must be between 15 and 3600 seconds".into(),
            )
            .into());
        }
        for author in &options.exclude_authors {
            if author.is_empty() || author.len() > 100 || author.chars().any(char::is_control) {
                return Err(PullRequestWatchError::Invalid(format!(
                    "excluded author {author:?} is not a valid login"
                ))
                .into());
            }
        }
        let target = resolve_github_target(repository, &[])?;
        let existing = if options.include_existing {
            Vec::new()
        } else {
            provider.list_open(&target.display_slug, REPOSITORY_WATCH_LIST_LIMIT)?
        };
        let mut kinds = options.event_kinds.clone();
        kinds.sort();
        kinds.dedup();
        let conn = self.store().connection_mut();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO repository_watches (
                 session_id, provider, canonical_repository, display_repository, status,
                 event_kinds_json, include_drafts, exclude_authors_json, auto_watch,
                 poll_interval_seconds, next_poll_at, created_at, updated_at
             ) VALUES (?1, 'github', ?2, ?3, 'active', ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?9)",
            params![
                session_id,
                target.coordination_key,
                target.display_slug,
                serde_json::to_string(&kinds).map_err(PullRequestWatchError::from)?,
                options.include_drafts,
                serde_json::to_string(&options.exclude_authors)
                    .map_err(PullRequestWatchError::from)?,
                options.auto_watch,
                options.poll_interval_seconds as i64,
                now_ms,
            ],
        )?;
        let id = tx.last_insert_rowid();
        for pr in &existing {
            tx.execute(
                "INSERT OR IGNORE INTO repository_watch_pull_requests
                     (watch_id, pr_number, is_open, is_draft, first_seen_at, last_seen_at)
                 VALUES (?1, ?2, 1, ?3, ?4, ?4)",
                params![id, pr.number, pr.is_draft, now_ms],
            )?;
        }
        crate::store::insert_event(
            &tx,
            now_ms,
            "watch.repository.started",
            Some(session_id),
            Some(
                &serde_json::json!({
                    "repository_watch_id": id,
                    "repository": target.display_slug,
                    "baseline_open_pull_requests": existing.len(),
                })
                .to_string(),
            ),
        )?;
        tx.commit()?;
        self.repository_watch(id)
    }

    pub fn repository_watches(
        &self,
        include_stopped: bool,
    ) -> Result<Vec<RepositoryWatch>, BrokerOpError> {
        let conn = self.store_ref().connection();
        let sql = format!(
            "{REPOSITORY_WATCH_SELECT} {} ORDER BY id",
            if include_stopped {
                ""
            } else {
                "WHERE status IN ('active', 'paused')"
            }
        );
        let mut statement = conn.prepare(&sql)?;
        let rows = statement.query_map([], repository_watch_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn repository_watch(&self, id: i64) -> Result<RepositoryWatch, BrokerOpError> {
        let conn = self.store_ref().connection();
        conn.query_row(
            &format!("{REPOSITORY_WATCH_SELECT} WHERE id = ?1"),
            [id],
            repository_watch_from_row,
        )
        .optional()?
        .transpose()?
        .ok_or_else(|| PullRequestWatchError::NotFound(id).into())
    }

    pub fn set_repository_watch_status(
        &mut self,
        id: i64,
        status: RepositoryWatchStatus,
        now_ms: i64,
    ) -> Result<RepositoryWatch, BrokerOpError> {
        let current = self.repository_watch(id)?;
        if current.status == RepositoryWatchStatus::Stopped
            && status != RepositoryWatchStatus::Stopped
        {
            return Err(PullRequestWatchError::Invalid(format!(
                "repository watch {id} is stopped and cannot be resumed; start a new one"
            ))
            .into());
        }
        self.store().connection().execute(
            "UPDATE repository_watches
             SET status = ?2, updated_at = ?3,
                 next_poll_at = CASE WHEN ?2 = 'active' THEN ?3 ELSE next_poll_at END
             WHERE id = ?1",
            params![id, status.as_str(), now_ms],
        )?;
        self.repository_watch(id)
    }
}
