//! Subscribing, claiming and completing deliveries.

use super::*;

impl Broker {
    pub fn subscribe_pull_request_delivery(
        &mut self,
        watch_id: i64,
        adapter: &str,
        target: &str,
        policy: DeliveryPolicy,
        now_ms: i64,
    ) -> Result<DeliverySubscription, BrokerOpError> {
        self.pull_request_watch(watch_id)?;
        validate_token("adapter", adapter, 64)?;
        validate_token("target", target, 512)?;
        Ok(self
            .store()
            .subscribe_pull_request_delivery(watch_id, adapter, target, policy, now_ms)?)
    }

    pub fn delivery_outbox(
        &self,
        adapter: Option<&str>,
        include_terminal: bool,
    ) -> Result<Vec<DeliveryOutboxItem>, BrokerOpError> {
        if let Some(adapter) = adapter {
            validate_token("adapter", adapter, 64)?;
        }
        Ok(self
            .store_ref()
            .delivery_outbox(adapter, include_terminal)?)
    }

    pub fn claim_next_delivery(
        &mut self,
        adapter: &str,
        worker: &str,
        claim_seconds: u64,
        now_ms: i64,
    ) -> Result<DeliveryClaimReport, BrokerOpError> {
        validate_token("adapter", adapter, 64)?;
        validate_token("worker", worker, 128)?;
        if !(15..=900).contains(&claim_seconds) {
            return Err(DeliveryError::Invalid(
                "claim duration must be between 15 and 900 seconds".into(),
            )
            .into());
        }
        let delivery = self
            .store()
            .claim_next_delivery(adapter, worker, claim_seconds, now_ms)?
            .map(|(item, subscription, watch, batch)| DeliveryEnvelope {
                schema_version: DELIVERY_ADAPTER_PROTOCOL_VERSION,
                prompt: render_delivery_prompt(&subscription, &watch, &batch),
                item,
                subscription,
                watch,
                batch,
            });
        Ok(DeliveryClaimReport {
            schema_version: DELIVERY_ADAPTER_PROTOCOL_VERSION,
            adapter: adapter.into(),
            worker: worker.into(),
            delivery,
        })
    }

    pub fn complete_delivery(
        &mut self,
        id: i64,
        worker: &str,
        generation: i64,
        completion: DeliveryCompletion,
        error_code: Option<&str>,
        now_ms: i64,
    ) -> Result<DeliveryOutboxItem, BrokerOpError> {
        validate_token("worker", worker, 128)?;
        if completion != DeliveryCompletion::Delivered {
            validate_token("error code", error_code.unwrap_or_default(), 128)?;
        } else if error_code.is_some() {
            return Err(DeliveryError::Invalid(
                "a delivered outcome must not include an error code".into(),
            )
            .into());
        }
        Ok(self
            .store()
            .complete_delivery(id, worker, generation, completion, error_code, now_ms)?)
    }
}
