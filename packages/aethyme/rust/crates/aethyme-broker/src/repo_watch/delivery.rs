//! Claiming and completing repository deliveries.

use super::*;

impl Broker {
    /// Claim the next due repository delivery for an adapter, with the same
    /// fencing and backoff as the pull-request outbox.
    pub fn claim_next_repository_delivery(
        &mut self,
        adapter: &str,
        worker: &str,
        claim_seconds: u64,
        now_ms: i64,
    ) -> Result<Option<RepositoryDeliveryEnvelope>, BrokerOpError> {
        let conn = self.store().connection_mut();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::outbox::retire_closed_session_deliveries(
            &tx,
            crate::outbox::OutboxTable::Repository,
            now_ms,
        )?;
        let row_id: Option<i64> = tx
            .query_row(
                &format!(
                    "SELECT o.id
                     FROM repository_delivery_outbox o
                     JOIN repository_delivery_subscriptions s ON s.id = o.subscription_id
                     WHERE s.adapter = ?1 AND s.active = 1 AND {}
                     ORDER BY o.id LIMIT 1",
                    crate::outbox::CLAIMABLE_PREDICATE_SQL
                ),
                params![adapter, now_ms],
                |row| row.get(0),
            )
            .optional()?;
        let Some(row_id) = row_id else {
            tx.commit()?;
            return Ok(None);
        };
        let claim_update =
            crate::outbox::claim_update_statement(crate::outbox::OutboxTable::Repository);
        tx.execute(
            &claim_update,
            params![
                row_id,
                worker,
                now_ms + claim_seconds as i64 * 1_000,
                now_ms
            ],
        )?;
        tx.commit()?;
        let envelope = self.repository_delivery_envelope(row_id + REPOSITORY_DELIVERY_ID_BASE)?;
        Ok(Some(envelope))
    }

    pub fn repository_delivery_envelope(
        &self,
        public_id: i64,
    ) -> Result<RepositoryDeliveryEnvelope, BrokerOpError> {
        let row_id = public_id - REPOSITORY_DELIVERY_ID_BASE;
        let conn = self.store_ref().connection();
        let item = conn
            .query_row(
                &format!("{REPOSITORY_OUTBOX_SELECT} WHERE o.id = ?1"),
                [row_id],
                repository_outbox_from_row,
            )
            .optional()?
            .transpose()?
            .ok_or(BrokerError::DeliveryOutboxNotFound(public_id))?;
        let subscription = self.repository_subscription(item.subscription_id)?;
        let watch = self.repository_watch(subscription.repository_watch_id)?;
        let event = conn
            .query_row(
                "SELECT id, watch_id, pr_number, kind, title, author, url, head_sha, is_draft, created_at
                 FROM repository_watch_events WHERE id = ?1",
                [item.event_id],
                repository_event_from_row,
            )
            .optional()?
            .transpose()?
            .ok_or(BrokerError::DeliveryOutboxNotFound(public_id))?;
        let template = load_review_prompt_template(self.main_root());
        let prompt = render_repository_prompt(&subscription, &watch, &event, template.as_deref());
        Ok(RepositoryDeliveryEnvelope {
            schema_version: crate::DELIVERY_ADAPTER_PROTOCOL_VERSION,
            item,
            subscription,
            watch,
            event,
            prompt,
        })
    }

    /// Complete a repository delivery. `public_id` is the id the claim reported.
    pub fn complete_repository_delivery(
        &mut self,
        public_id: i64,
        worker: &str,
        generation: i64,
        completion: DeliveryCompletion,
        error_code: Option<&str>,
        now_ms: i64,
    ) -> Result<RepositoryDeliveryItem, BrokerOpError> {
        let envelope = self.repository_delivery_envelope(public_id)?;
        let current = &envelope.item;
        if !crate::outbox::claim_is_current(
            current.status,
            current.claimed_by.as_deref(),
            current.generation,
            current.claim_expires_at,
            worker,
            generation,
            now_ms,
        ) {
            return Err(BrokerError::DeliveryClaimChanged {
                id: public_id,
                worker: worker.into(),
                generation,
            }
            .into());
        }
        let (status, delivered_at) =
            crate::outbox::completion_state(completion, current.attempt_count, now_ms);
        let row_id = public_id - REPOSITORY_DELIVERY_ID_BASE;
        let session_id = envelope.watch.session_id;
        let subscription_id = envelope.subscription.id;
        let adapter = envelope.subscription.adapter.clone();
        let conn = self.store().connection_mut();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let completion_update =
            crate::outbox::completion_update_statement(crate::outbox::OutboxTable::Repository);
        let updated = tx.execute(
            &completion_update,
            params![
                row_id,
                status.as_str(),
                error_code,
                delivered_at,
                now_ms,
                generation,
                worker
            ],
        )?;
        if updated != 1 {
            return Err(BrokerError::DeliveryClaimChanged {
                id: public_id,
                worker: worker.into(),
                generation,
            }
            .into());
        }
        crate::store::insert_event(
            &tx,
            now_ms,
            &format!("delivery.repository.{}", status.as_str()),
            Some(session_id),
            Some(
                &serde_json::json!({
                    "delivery_id": public_id,
                    "subscription_id": subscription_id,
                    "adapter": adapter,
                    "status": status,
                    "generation": generation,
                })
                .to_string(),
            ),
        )?;
        tx.commit()?;
        Ok(self.repository_delivery_envelope(public_id)?.item)
    }
}

/// Whether a delivery id names the repository outbox.
pub fn is_repository_delivery_id(id: i64) -> bool {
    id >= REPOSITORY_DELIVERY_ID_BASE
}
