//! Spans and compaction of a metrics row.

/// Fold the spans recorded anywhere during the command into its metric
/// fields. A phase or count the command named itself wins over a span of the
/// same name; `phase_counts` says how many times each span ran, beside any
/// counts the command attached.
pub(in super::super) fn with_spans(
    mut fields: serde_json::Map<String, serde_json::Value>,
    spans: &crate::phase_telemetry::Recorder,
) -> serde_json::Map<String, serde_json::Value> {
    // Attached facts (a lock's queue position, who held it) are top-level
    // fields; one the command attached itself under the same name wins.
    for (name, value) in spans.attachments() {
        fields.entry(name).or_insert(value);
    }
    if aethyme_engine::phase_spans::coverage::enabled() {
        let mut micros = spans.totals_micros();
        micros.retain(|name, _| {
            name.starts_with("knowledge_")
                || name.starts_with("store_")
                || name == "broker_open"
                || name == "hook_dispatch"
        });
        if !micros.is_empty() {
            fields.insert("knowledge_phase_us".into(), serde_json::json!(micros));
        }
    }
    let (millis, counts) = spans.totals();
    if millis.is_empty() {
        return fields;
    }
    let phases = object_field(&mut fields, "phase_timings_ms");
    for (name, elapsed) in millis {
        phases.entry(name).or_insert(elapsed.into());
    }
    let named = object_field(&mut fields, "phase_counts");
    for (name, count) in counts {
        named.entry(name).or_insert(count.into());
    }
    fields
}

/// Drop what a reader can recompute, so a row carries only information.
/// Absent means the same as the dropped value, and no key is renamed:
///
/// - a `phase_timings_ms` entry of 0 is dropped (a span that ran in under a
///   millisecond keeps its `phase_counts` entry, which says it ran);
/// - a `phase_counts` entry of 0 is dropped, and so is one of 1 whose name
///   still has a `phase_timings_ms` entry (a timed span ran once);
/// - null fields and empty objects or arrays are dropped, at any depth.
///
/// Readers therefore take a missing timing as 0, and a missing count as 1
/// when the name has a timing and 0 when it has none.
pub(in super::super) fn compact_row_fields(
    fields: &mut serde_json::Map<String, serde_json::Value>,
) {
    if let Some(serde_json::Value::Object(timings)) = fields.get_mut("phase_timings_ms") {
        timings.retain(|_, value| value.as_u64() != Some(0));
    }
    let timed: std::collections::BTreeSet<String> = match fields.get("phase_timings_ms") {
        Some(serde_json::Value::Object(timings)) => timings.keys().cloned().collect(),
        _ => Default::default(),
    };
    if let Some(serde_json::Value::Object(counts)) = fields.get_mut("phase_counts") {
        counts.retain(|name, value| match value.as_u64() {
            Some(0) => false,
            Some(1) => !timed.contains(name),
            _ => true,
        });
    }
    prune_empty(fields);
}

fn prune_empty(fields: &mut serde_json::Map<String, serde_json::Value>) {
    for value in fields.values_mut() {
        if let serde_json::Value::Object(inner) = value {
            prune_empty(inner);
        }
    }
    fields.retain(|_, value| match value {
        serde_json::Value::Null => false,
        serde_json::Value::Object(inner) => !inner.is_empty(),
        serde_json::Value::Array(items) => !items.is_empty(),
        _ => true,
    });
}

/// The object at `key`, created when absent. Every reader of these rows
/// expects an object there, so a command that attached anything else is a
/// bug: the value is replaced (and the spans recorded) rather than the spans
/// being dropped without a trace.
fn object_field<'a>(
    fields: &'a mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> &'a mut serde_json::Map<String, serde_json::Value> {
    let value = fields
        .entry(key)
        .or_insert_with(|| serde_json::Value::Object(Default::default()));
    if !value.is_object() {
        *value = serde_json::Value::Object(Default::default());
    }
    match value {
        serde_json::Value::Object(object) => object,
        _ => unreachable!("replaced by an object above"),
    }
}
