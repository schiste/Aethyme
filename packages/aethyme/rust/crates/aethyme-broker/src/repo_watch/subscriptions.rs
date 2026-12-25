//! Delivery subscriptions and the outbox.

use super::*;

impl Broker {
    pub fn subscribe_repository_delivery(
        &mut self,
        watch_id: i64,
        adapter: &str,
        target: &str,
        policy: RepositoryDeliveryPolicy,
        now_ms: i64,
    ) -> Result<RepositoryDeliverySubscription, BrokerOpError> {
        let watch = self.repository_watch(watch_id)?;
        crate::delivery::validate_token("adapter", adapter, 64)?;
        crate::delivery::validate_token("target", target, 512)?;
        let conn = self.store().connection_mut();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO repository_delivery_subscriptions
                 (watch_id, adapter, target, policy, active, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)
             ON CONFLICT(watch_id, adapter, target) DO UPDATE SET
                 policy = excluded.policy, active = 1, updated_at = excluded.updated_at",
            params![watch_id, adapter, target, policy.as_str(), now_ms],
        )?;
        let id: i64 = tx.query_row(
            "SELECT id FROM repository_delivery_subscriptions
             WHERE watch_id = ?1 AND adapter = ?2 AND target = ?3",
            params![watch_id, adapter, target],
            |row| row.get(0),
        )?;
        crate::store::insert_event(
            &tx,
            now_ms,
            "delivery.repository.subscribed",
            Some(watch.session_id),
            Some(
                &serde_json::json!({
                    "subscription_id": id,
                    "repository_watch_id": watch_id,
                    "adapter": adapter,
                    "policy": policy,
                })
                .to_string(),
            ),
        )?;
        tx.commit()?;
        self.repository_subscription(id)
    }

    pub(super) fn repository_subscription(
        &self,
        id: i64,
    ) -> Result<RepositoryDeliverySubscription, BrokerOpError> {
        let conn = self.store_ref().connection();
        conn.query_row(
            "SELECT id, watch_id, adapter, target, policy, active, created_at, updated_at
             FROM repository_delivery_subscriptions WHERE id = ?1",
            [id],
            repository_subscription_from_row,
        )
        .optional()?
        .transpose()?
        .ok_or_else(|| PullRequestWatchError::NotFound(id).into())
    }

    /// Pending and claimed repository deliveries, optionally for one adapter.
    pub fn repository_delivery_outbox(
        &self,
        adapter: Option<&str>,
        include_terminal: bool,
    ) -> Result<Vec<RepositoryDeliveryItem>, BrokerOpError> {
        let conn = self.store_ref().connection();
        let mut sql = format!(
            "{REPOSITORY_OUTBOX_SELECT} JOIN repository_delivery_subscriptions s ON s.id = o.subscription_id WHERE 1 = 1"
        );
        if adapter.is_some() {
            sql.push_str(" AND s.adapter = ?1");
        }
        if !include_terminal {
            sql.push_str(" AND o.status IN ('pending', 'claimed')");
        }
        sql.push_str(" ORDER BY o.id");
        let mut statement = conn.prepare(&sql)?;
        let rows = match adapter {
            Some(adapter) => statement.query_map([adapter], repository_outbox_from_row)?,
            None => statement.query_map([], repository_outbox_from_row)?,
        };
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }
}
