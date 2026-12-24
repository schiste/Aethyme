//! A claimed delivery from either outbox.

use super::*;

/// A claimed delivery from either outbox, reduced to what dispatch needs.
pub(super) struct ClaimedDelivery {
    pub(super) id: i64,
    pub(super) generation: i64,
    pub(super) session_id: i64,
    pub(super) source: &'static str,
    pub(super) prompt: String,
}

impl ClaimedDelivery {
    pub(super) fn from_pull_request(envelope: crate::DeliveryEnvelope) -> Self {
        Self {
            id: envelope.item.id,
            generation: envelope.item.generation,
            session_id: envelope.watch.session_id,
            source: "pull_request",
            prompt: envelope.prompt,
        }
    }

    pub(super) fn from_repository(envelope: crate::RepositoryDeliveryEnvelope) -> Self {
        Self {
            id: envelope.item.id,
            generation: envelope.item.generation,
            session_id: envelope.watch.session_id,
            source: "repository",
            prompt: envelope.prompt,
        }
    }
}

pub(super) fn complete_any_delivery(
    broker: &mut crate::Broker,
    id: i64,
    worker: &str,
    generation: i64,
    completion: crate::DeliveryCompletion,
    error_code: Option<&str>,
) -> Result<(), UsageError> {
    if crate::is_repository_delivery_id(id) {
        broker.complete_repository_delivery(
            id,
            worker,
            generation,
            completion,
            error_code,
            now_ms(),
        )?;
    } else {
        broker.complete_delivery(id, worker, generation, completion, error_code, now_ms())?;
    }
    Ok(())
}
