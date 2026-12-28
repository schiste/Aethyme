//! `deliveries list` and `deliveries claim`.

use super::*;

pub(super) fn list_deliveries(
    broker: &mut crate::Broker,
    parsed: &Parsed,
) -> Result<(), UsageError> {
    let items = broker.delivery_outbox(parsed.adapter.as_deref(), parsed.all)?;
    let repository_items =
        broker.repository_delivery_outbox(parsed.adapter.as_deref(), parsed.all)?;
    if parsed.json {
        // One array: pull-request items carry `batch_id`, repository
        // items carry `source: "repository"` and `event_id`.
        let mut values = Vec::with_capacity(items.len() + repository_items.len());
        for item in &items {
            values.push(serde_json::to_value(item)?);
        }
        for item in &repository_items {
            values.push(serde_json::to_value(item)?);
        }
        out!("{}", serde_json::to_string_pretty(&values)?);
    } else if items.is_empty() && repository_items.is_empty() {
        out!("No delivery outbox items.");
    } else {
        for item in items {
            out!(
                "Delivery {}: batch {}, subscription {}, {}, generation {}, attempts {}",
                item.id,
                item.batch_id,
                item.subscription_id,
                item.status.as_str(),
                item.generation,
                item.attempt_count,
            );
        }
        for item in repository_items {
            out!(
                "Delivery {}: repository event {}, subscription {}, {}, generation {}, attempts {}",
                item.id,
                item.event_id,
                item.subscription_id,
                item.status.as_str(),
                item.generation,
                item.attempt_count,
            );
        }
    }
    Ok(())
}

pub(super) fn claim(broker: &mut crate::Broker, parsed: &Parsed) -> Result<(), UsageError> {
    let adapter = parsed
        .adapter
        .as_deref()
        .ok_or_else(|| UsageError::Message("deliveries claim requires --adapter <name>".into()))?;
    let worker = parsed
        .worker
        .as_deref()
        .ok_or_else(|| UsageError::Message("deliveries claim requires --worker <id>".into()))?;
    let report = broker.claim_next_delivery(
        adapter,
        worker,
        parsed
            .seconds
            .unwrap_or(crate::DEFAULT_DELIVERY_CLAIM_SECONDS),
        now_ms(),
    )?;
    if report.delivery.is_none() {
        if claim_from_repository(broker, parsed, adapter, worker, report.schema_version)? {
            return Ok(());
        }
        mark_idle_delivery_poll();
    }
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else if let Some(delivery) = report.delivery {
        out!(
            "Claimed delivery {} generation {} for {}. Use --json to read its structured envelope and prompt.",
            delivery.item.id,
            delivery.item.generation,
            delivery.subscription.target,
        );
    } else {
        out!("No pending delivery for adapter {adapter}.");
    }
    Ok(())
}

/// Whether the repository outbox had a delivery, which is then printed.
fn claim_from_repository(
    broker: &mut crate::Broker,
    parsed: &Parsed,
    adapter: &str,
    worker: &str,
    schema_version: u32,
) -> Result<bool, UsageError> {
    let repository = broker.claim_next_repository_delivery(
        adapter,
        worker,
        parsed
            .seconds
            .unwrap_or(crate::DEFAULT_DELIVERY_CLAIM_SECONDS),
        now_ms(),
    )?;
    if let Some(delivery) = repository {
        if parsed.json {
            out!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "schema_version": schema_version,
                    "claimed": true,
                    "delivery": delivery,
                }))?
            );
        } else {
            out!(
                "Claimed delivery {} generation {} for {}. Use --json to read its structured envelope and prompt.",
                delivery.item.id,
                delivery.item.generation,
                delivery.subscription.target,
            );
        }
        return Ok(true);
    }
    Ok(false)
}
