//! Claim and complete outbox deliveries.

use super::*;

impl BrokerStore {
    pub fn claim_next_delivery(
        &mut self,
        adapter: &str,
        worker: &str,
        claim_seconds: u64,
        now: i64,
    ) -> Result<
        Option<(
            DeliveryOutboxItem,
            DeliverySubscription,
            PullRequestWatch,
            PullRequestActivityBatch,
        )>,
        BrokerError,
    > {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::outbox::retire_closed_session_deliveries(
            &tx,
            crate::outbox::OutboxTable::PullRequest,
            now,
        )?;
        let id = tx
            .query_row(
                &format!(
                    "SELECT o.id
                     FROM delivery_outbox o
                     JOIN delivery_subscriptions s ON s.id = o.subscription_id
                     WHERE s.adapter = ?1 AND s.active = 1 AND {}
                     ORDER BY o.id LIMIT 1",
                    crate::outbox::CLAIMABLE_PREDICATE_SQL
                ),
                params![adapter, now],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        let Some(id) = id else {
            tx.commit()?;
            return Ok(None);
        };
        let claim_update =
            crate::outbox::claim_update_statement(crate::outbox::OutboxTable::PullRequest);
        tx.execute(
            &claim_update,
            params![id, worker, now + claim_seconds as i64 * 1_000, now],
        )?;
        tx.commit()?;
        self.delivery_context(id).map(Some)
    }

    pub fn complete_delivery(
        &mut self,
        id: i64,
        worker: &str,
        generation: i64,
        completion: DeliveryCompletion,
        error_code: Option<&str>,
        now: i64,
    ) -> Result<DeliveryOutboxItem, BrokerError> {
        let (current, subscription, watch, _) = self.delivery_context(id)?;
        if !crate::outbox::claim_is_current(
            current.status,
            current.claimed_by.as_deref(),
            current.generation,
            current.claim_expires_at,
            worker,
            generation,
            now,
        ) {
            return Err(BrokerError::DeliveryClaimChanged {
                id,
                worker: worker.into(),
                generation,
            });
        }
        let (status, delivered_at) =
            crate::outbox::completion_state(completion, current.attempt_count, now);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let completion_update =
            crate::outbox::completion_update_statement(crate::outbox::OutboxTable::PullRequest);
        let updated = tx.execute(
            &completion_update,
            params![
                id,
                status.as_str(),
                error_code,
                delivered_at,
                now,
                generation,
                worker,
            ],
        )?;
        if updated != 1 {
            return Err(BrokerError::DeliveryClaimChanged {
                id,
                worker: worker.into(),
                generation,
            });
        }
        let payload = serde_json::json!({
            "delivery_id": id,
            "subscription_id": subscription.id,
            "adapter": subscription.adapter,
            "status": status,
            "generation": generation,
        })
        .to_string();
        insert_event(
            &tx,
            now,
            &format!("delivery.{}", status.as_str()),
            Some(watch.session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        self.delivery_outbox_item(id)?
            .ok_or(BrokerError::DeliveryOutboxNotFound(id))
    }

    /// The connection, for broker modules that own their own tables
    /// (repository watches, #606) rather than growing this file further.
    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }

    pub(crate) fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}
