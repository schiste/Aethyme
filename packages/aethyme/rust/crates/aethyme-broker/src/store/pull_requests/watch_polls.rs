//! Record watch polls and read activity batches.

use super::*;

impl BrokerStore {
    pub(crate) fn record_pull_request_watch_poll(
        &mut self,
        id: i64,
        snapshot: &PullRequestSnapshot,
        cursor_digest: &str,
        status: PullRequestWatchStatus,
        now: i64,
    ) -> Result<PullRequestWatchPollStorageResult, BrokerError> {
        let current = self
            .pull_request_watch(id)?
            .ok_or(BrokerError::InvalidEnumValue {
                field: "pull_request_watch.id",
                value: id.to_string(),
            })?;
        let next_poll_at = (status == PullRequestWatchStatus::Active)
            .then_some(now + current.poll_interval_seconds as i64 * 1_000);
        let tx = self.conn.transaction()?;
        let mut new_activity_ids = Vec::new();
        let mut new_activity_identities = Vec::new();
        for activity in &snapshot.activities {
            let (activity_id, inserted) = upsert_pull_request_activity(&tx, id, activity, now)?;
            if inserted {
                new_activity_ids.push(activity_id);
                new_activity_identities.push(format!(
                    "{}:{}",
                    activity.kind.as_str(),
                    activity.provider_id
                ));
            }
        }
        new_activity_identities.sort();
        let batch_id = if new_activity_ids.is_empty() {
            None
        } else {
            let digest_input =
                serde_json::to_vec(&(id, snapshot.head_sha.as_str(), &new_activity_identities))
                    .expect("serializing batch identity cannot fail");
            let batch_digest = format!("{:x}", Sha256::digest(digest_input));
            tx.execute(
                "INSERT INTO pull_request_activity_batches (
                     watch_id, head_sha, digest, activity_count, status, created_at
                 ) VALUES (?1, ?2, ?3, ?4, 'pending', ?5)",
                params![
                    id,
                    snapshot.head_sha,
                    batch_digest,
                    new_activity_ids.len() as i64,
                    now,
                ],
            )?;
            let batch_id = tx.last_insert_rowid();
            for activity_id in &new_activity_ids {
                tx.execute(
                    "INSERT INTO pull_request_activity_batch_items (batch_id, activity_id)
                     VALUES (?1, ?2)",
                    params![batch_id, activity_id],
                )?;
            }
            tx.execute(
                "INSERT OR IGNORE INTO delivery_outbox (
                     subscription_id, batch_id, status, created_at, updated_at
                 )
                 SELECT id, ?1, 'pending', ?2, ?2
                 FROM delivery_subscriptions
                 WHERE watch_id = ?3 AND active = 1",
                params![batch_id, now, id],
            )?;
            Some(batch_id)
        };
        tx.execute(
            "UPDATE pull_request_watches
             SET target_branch = ?2, head_sha = ?3, is_draft = ?4,
                 status = ?5, cursor_digest = ?6, last_polled_at = ?7,
                 next_poll_at = ?8, last_error_code = NULL, updated_at = ?7
             WHERE id = ?1",
            params![
                id,
                snapshot.target_branch,
                snapshot.head_sha,
                snapshot.is_draft,
                status.as_str(),
                cursor_digest,
                now,
                next_poll_at,
            ],
        )?;
        // The provider's own open and merge instants, recorded on first sight.
        // Both are in the same transaction as the poll that observed them, so a
        // crash cannot leave a poll that saw a merge with nothing recording it.
        //
        // Written on *every* poll rather than only on transition, because the
        // first poll of a pull request that is already merged is the only poll
        // that can ever observe the opening, and a watch that starts late must
        // still recover the provider's `createdAt`.
        if let Some(created_at_ms) = snapshot.created_at_ms {
            upsert_pull_request_milestone_in_tx(
                &tx,
                &current.display_repository,
                snapshot.number,
                Some(current.session_id),
                Some(created_at_ms),
                None,
                now,
            )?;
        }
        if let Some(merged_at_ms) = snapshot.merged_at_ms {
            upsert_pull_request_milestone_in_tx(
                &tx,
                &current.display_repository,
                snapshot.number,
                Some(current.session_id),
                None,
                Some(merged_at_ms),
                now,
            )?;
        }
        let payload = serde_json::json!({
            "watch_id": id,
            "head_sha": snapshot.head_sha,
            "status": status,
            "activity_count": snapshot.activities.len(),
            "new_activity_count": new_activity_ids.len(),
            "batch_id": batch_id,
        })
        .to_string();
        insert_event(
            &tx,
            now,
            "pr_watch.polled",
            Some(current.session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        let watch = self
            .pull_request_watch(id)?
            .ok_or(BrokerError::InvalidEnumValue {
                field: "pull_request_watch.id",
                value: id.to_string(),
            })?;
        let batch = batch_id
            .map(|batch_id| self.pull_request_activity_batch(batch_id))
            .transpose()?
            .flatten();
        Ok(PullRequestWatchPollStorageResult { watch, batch })
    }

    pub(crate) fn record_pull_request_watch_failure(
        &mut self,
        id: i64,
        error_code: &str,
        retry_at: i64,
        now: i64,
        attempted: bool,
    ) -> Result<PullRequestWatch, BrokerError> {
        let current = self
            .pull_request_watch(id)?
            .ok_or(BrokerError::InvalidEnumValue {
                field: "pull_request_watch.id",
                value: id.to_string(),
            })?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE pull_request_watches
             SET last_polled_at = CASE WHEN ?5 THEN ?2 ELSE last_polled_at END,
                 next_poll_at = ?3, last_error_code = ?4, updated_at = ?2
             WHERE id = ?1 AND status = 'active'",
            params![id, now, retry_at, error_code, attempted],
        )?;
        let payload = serde_json::json!({
            "watch_id": id,
            "error_code": error_code,
            "retry_at": retry_at,
        })
        .to_string();
        insert_event(
            &tx,
            now,
            if attempted {
                "pr_watch.poll_failed"
            } else {
                "pr_watch.poll_deferred"
            },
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

    pub fn pull_request_activity_batches(
        &self,
        watch_id: i64,
        include_acknowledged: bool,
    ) -> Result<Vec<PullRequestActivityBatch>, BrokerError> {
        let sql = if include_acknowledged {
            "SELECT id FROM pull_request_activity_batches WHERE watch_id = ?1 ORDER BY id"
        } else {
            "SELECT id FROM pull_request_activity_batches WHERE watch_id = ?1 AND status = 'pending' ORDER BY id"
        };
        let mut statement = self.conn.prepare(sql)?;
        let ids = statement
            .query_map([watch_id], |row| row.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        ids.into_iter()
            .map(|id| {
                self.pull_request_activity_batch(id)?
                    .ok_or(BrokerError::PullRequestActivityBatchNotFound(id))
            })
            .collect()
    }

    pub fn pull_request_activity_batch(
        &self,
        batch_id: i64,
    ) -> Result<Option<PullRequestActivityBatch>, BrokerError> {
        let header = self
            .conn
            .query_row(
                "SELECT watch_id, head_sha, digest, status, ack_outcome,
                        ack_reason_digest, created_at, acknowledged_at
                 FROM pull_request_activity_batches WHERE id = ?1",
                [batch_id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            watch_id,
            head_sha,
            digest,
            status,
            ack_outcome,
            ack_reason_digest,
            created_at,
            acknowledged_at,
        )) = header
        else {
            return Ok(None);
        };
        let mut statement = self.conn.prepare(
            "SELECT a.id, a.watch_id, a.kind, a.provider_id, a.author, a.state,
                    a.url, a.provider_updated_at, a.first_seen_at, a.last_seen_at
             FROM pull_request_activities a
             JOIN pull_request_activity_batch_items i ON i.activity_id = a.id
             WHERE i.batch_id = ?1 ORDER BY a.kind, a.provider_id",
        )?;
        let activities = statement
            .query_map([batch_id], pull_request_activity_from_row)?
            .map(|row| row?)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(PullRequestActivityBatch {
            id: batch_id,
            watch_id,
            head_sha,
            digest,
            activities,
            status: PullRequestBatchStatus::parse(&status)?,
            ack_outcome: ack_outcome
                .as_deref()
                .map(PullRequestBatchAckOutcome::parse)
                .transpose()?,
            ack_reason_digest,
            created_at,
            acknowledged_at,
        }))
    }
}
