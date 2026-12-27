//! One outbox item and its context.

use super::*;

impl BrokerStore {
    pub fn delivery_outbox_item(&self, id: i64) -> Result<Option<DeliveryOutboxItem>, BrokerError> {
        self.conn
            .query_row(
                &(DELIVERY_OUTBOX_SELECT.to_owned() + " WHERE o.id = ?1"),
                [id],
                delivery_outbox_from_row,
            )
            .optional()?
            .transpose()
    }

    pub(in super::super) fn delivery_context(
        &self,
        id: i64,
    ) -> Result<
        (
            DeliveryOutboxItem,
            DeliverySubscription,
            PullRequestWatch,
            PullRequestActivityBatch,
        ),
        BrokerError,
    > {
        let item = self
            .delivery_outbox_item(id)?
            .ok_or(BrokerError::DeliveryOutboxNotFound(id))?;
        let subscription = self
            .delivery_subscription(item.subscription_id)?
            .ok_or(BrokerError::DeliveryOutboxNotFound(id))?;
        let watch = self
            .pull_request_watch(subscription.watch_id)?
            .ok_or(BrokerError::DeliveryOutboxNotFound(id))?;
        let batch = self
            .pull_request_activity_batch(item.batch_id)?
            .ok_or(BrokerError::DeliveryOutboxNotFound(id))?;
        Ok((item, subscription, watch, batch))
    }
}
