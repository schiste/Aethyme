//! Subscribe to and acknowledge pull request delivery.

use super::*;

impl BrokerStore {
    pub fn acknowledge_pull_request_activity_batch(
        &mut self,
        batch_id: i64,
        outcome: PullRequestBatchAckOutcome,
        reason_digest: &str,
        now: i64,
    ) -> Result<PullRequestActivityBatch, BrokerError> {
        let current = self
            .pull_request_activity_batch(batch_id)?
            .ok_or(BrokerError::PullRequestActivityBatchNotFound(batch_id))?;
        if current.status == PullRequestBatchStatus::Acknowledged {
            if current.ack_outcome == Some(outcome)
                && current.ack_reason_digest.as_deref() == Some(reason_digest)
            {
                return Ok(current);
            }
            return Err(BrokerError::PullRequestActivityBatchAckConflict(batch_id));
        }
        let session_id = self
            .pull_request_watch(current.watch_id)?
            .map(|watch| watch.session_id);
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE pull_request_activity_batches
             SET status = 'acknowledged', ack_outcome = ?2,
                 ack_reason_digest = ?3, acknowledged_at = ?4
             WHERE id = ?1 AND status = 'pending'",
            params![batch_id, outcome.as_str(), reason_digest, now],
        )?;
        let payload = serde_json::json!({
            "batch_id": batch_id,
            "watch_id": current.watch_id,
            "outcome": outcome,
        })
        .to_string();
        insert_event(
            &tx,
            now,
            "pr_watch.batch_acknowledged",
            session_id,
            Some(&payload),
        )?;
        tx.commit()?;
        self.pull_request_activity_batch(batch_id)?
            .ok_or(BrokerError::PullRequestActivityBatchNotFound(batch_id))
    }

    // ── provider-neutral delivery outbox ─────────────────────────────

    pub fn subscribe_pull_request_delivery(
        &mut self,
        watch_id: i64,
        adapter: &str,
        target: &str,
        policy: DeliveryPolicy,
        now: i64,
    ) -> Result<DeliverySubscription, BrokerError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO delivery_subscriptions (
                 watch_id, adapter, target, policy, active, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)
             ON CONFLICT(watch_id, adapter, target) DO UPDATE SET
                 policy = excluded.policy, active = 1, updated_at = excluded.updated_at",
            params![watch_id, adapter, target, policy.as_str(), now],
        )?;
        let subscription_id = tx.query_row(
            "SELECT id FROM delivery_subscriptions
             WHERE watch_id = ?1 AND adapter = ?2 AND target = ?3",
            params![watch_id, adapter, target],
            |row| row.get::<_, i64>(0),
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO delivery_outbox (
                 subscription_id, batch_id, status, created_at, updated_at
             )
             SELECT ?1, id, 'pending', ?2, ?2
             FROM pull_request_activity_batches
             WHERE watch_id = ?3 AND status = 'pending'",
            params![subscription_id, now, watch_id],
        )?;
        let payload = serde_json::json!({
            "subscription_id": subscription_id,
            "watch_id": watch_id,
            "adapter": adapter,
            "policy": policy,
        })
        .to_string();
        let session_id = tx.query_row(
            "SELECT session_id FROM pull_request_watches WHERE id = ?1",
            [watch_id],
            |row| row.get::<_, i64>(0),
        )?;
        insert_event(
            &tx,
            now,
            "delivery.subscribed",
            Some(session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        self.delivery_subscription(subscription_id)?
            .ok_or(BrokerError::InvalidEnumValue {
                field: "delivery_subscription.id",
                value: subscription_id.to_string(),
            })
    }

    pub fn delivery_subscription(
        &self,
        id: i64,
    ) -> Result<Option<DeliverySubscription>, BrokerError> {
        self.conn
            .query_row(
                &(DELIVERY_SUBSCRIPTION_SELECT.to_owned() + " WHERE id = ?1"),
                [id],
                delivery_subscription_from_row,
            )
            .optional()?
            .transpose()
    }

    pub fn delivery_outbox(
        &self,
        adapter: Option<&str>,
        include_terminal: bool,
    ) -> Result<Vec<DeliveryOutboxItem>, BrokerError> {
        let mut sql = DELIVERY_OUTBOX_SELECT.to_owned()
            + " JOIN delivery_subscriptions s ON s.id = o.subscription_id WHERE 1 = 1";
        if adapter.is_some() {
            sql.push_str(" AND s.adapter = ?1");
        }
        if !include_terminal {
            sql.push_str(" AND o.status IN ('pending', 'claimed')");
        }
        sql.push_str(" ORDER BY o.id");
        let mut statement = self.conn.prepare(&sql)?;
        let rows = if let Some(adapter) = adapter {
            statement.query_map([adapter], delivery_outbox_from_row)?
        } else {
            statement.query_map([], delivery_outbox_from_row)?
        };
        rows.map(|row| row?).collect()
    }
}
