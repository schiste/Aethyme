//! `deliveries complete`.

use super::*;

pub(super) fn complete(broker: &mut crate::Broker, parsed: &Parsed) -> Result<(), UsageError> {
    let id = parsed.note_id.ok_or_else(|| {
        UsageError::Message("deliveries complete requires --id <delivery-id>".into())
    })?;
    let worker = parsed
        .worker
        .as_deref()
        .ok_or_else(|| UsageError::Message("deliveries complete requires --worker <id>".into()))?;
    let generation = parsed.generation.ok_or_else(|| {
        UsageError::Message("deliveries complete requires --generation <n>".into())
    })?;
    let completion = match parsed.outcome.as_deref() {
        Some("delivered") => crate::DeliveryCompletion::Delivered,
        Some("retry") => crate::DeliveryCompletion::Retry,
        Some("failed") => crate::DeliveryCompletion::Failed,
        _ => {
            return Err(UsageError::Message(
                "deliveries complete requires --outcome delivered|retry|failed".into(),
            ));
        }
    };
    if crate::is_repository_delivery_id(id) {
        let item = broker.complete_repository_delivery(
            id,
            worker,
            generation,
            completion,
            parsed.error_code.as_deref(),
            now_ms(),
        )?;
        if parsed.json {
            out!("{}", serde_json::to_string_pretty(&item)?);
        } else {
            out!("Delivery {} is {}.", item.id, item.status.as_str());
        }
        return Ok(());
    }
    let item = broker.complete_delivery(
        id,
        worker,
        generation,
        completion,
        parsed.error_code.as_deref(),
        now_ms(),
    )?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&item)?);
    } else {
        out!("Delivery {} is {}.", item.id, item.status.as_str());
    }
    Ok(())
}
