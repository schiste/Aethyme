//! Counting what happened.

use super::*;

/// Count `event` in the phase counters and in the durable status summary.
pub(crate) fn record(store: &BrokerStore, event: ChurnEvent) {
    crate::phase_telemetry::add(event.name(), std::time::Duration::ZERO);
    update(store, |day| {
        *day.counts.entry(event.name().to_string()).or_default() += 1;
    });
}

/// Count how long a start spent preparing the checkout (a new allocation or
/// a reuse's restore).
pub(crate) fn record_prepare(store: &BrokerStore, elapsed: std::time::Duration) {
    let ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    update(store, |day| {
        day.prepare_count += 1;
        day.prepare_ms_total = day.prepare_ms_total.saturating_add(ms);
        day.prepare_ms_max = day.prepare_ms_max.max(ms);
    });
}
