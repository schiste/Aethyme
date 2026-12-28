use serde_json::{Value, json};

// M0 v1 serializes only observed buckets plus an explicit rounding / idle remainder.
// Never copy arbitrary labels or critical-path detail into the public projection.
const BUCKETS: &[&str] = &[
    "broker_service",
    "child_process_wait",
    "git",
    "network_provider_wait",
    "repository_setup",
    "repository_dependency",
    "hook_execution",
    "repository_test",
    "ci_queue_wait",
    "ci_execution",
    "lock_wait",
    "capacity_wait",
    "unknown",
];

fn add_partition(
    totals: &mut std::collections::BTreeMap<String, u64>,
    metric: &Value,
    ms: u64,
) -> Option<()> {
    let report = &metric["latency_attribution"];
    if report["schema_version"] != 1
        || report["censored_spans"] != 0
        || report["dropped_spans"] != 0
        || report["elapsed_ms"].as_u64()? != ms
        || metric["duration_ms"].as_u64()? != ms
    {
        return None;
    }
    let partition = report["exclusive_wall_ms"].as_object()?;
    partition.get("unknown")?;
    let mut next = totals.clone();
    let mut sum = 0u64;
    for (key, value) in partition {
        if !BUCKETS.contains(&key.as_str()) {
            return None;
        }
        let duration = value.as_u64()?;
        sum = sum.checked_add(duration)?;
        let bucket = next.entry(key.clone()).or_default();
        *bucket = bucket.checked_add(duration)?;
    }
    if sum != ms {
        return None;
    }
    *totals = next;
    Some(())
}

// The engine recorder always records enrollment. Compaction retains either
// the count (sub-millisecond) or duration. A command label alone is ambiguous.
fn engine_row(metric: &Value) -> bool {
    let Some(command) = metric["command"].as_str() else {
        return false;
    };
    matches!(
        command.split('.').next(),
        Some("knowledge" | "explore" | "graph" | "task" | "query" | "facts" | "analyze")
    ) && ["phase_timings_ms", "phase_counts"].iter().any(|field| {
        metric[*field]["engine_metric_enrollment"]
            .as_u64()
            .is_some_and(|n| n > 0)
    })
}

pub(super) fn aggregate(rows: &[Value]) -> Value {
    let mut observed = 0u64;
    let mut expected = 0u64;
    let mut samples = 0usize;
    let mut elapsed = 0u64;
    let mut engine_samples = 0usize;
    let mut engine_ms = 0u64;
    let mut totals = std::collections::BTreeMap::new();
    let mut attribution_samples = 0usize;
    let mut partition_ms = 0u64;
    let mut reasons = std::collections::BTreeSet::new();
    for metric in rows {
        let row = &metric["knowledge_coverage"];
        if row["schema_version"] == 1
            && let (Some(ms), Some(n), Some(m), Some(open)) = (
                row["duration_ms"].as_u64(),
                row["observed"].as_u64(),
                row["expected"].as_u64(),
                row["open"].as_u64(),
            )
            && matches!(m, 2 | 4)
            && n <= m
            && metric["duration_ms"].as_u64() == Some(ms)
            && let Some(next_elapsed) = elapsed.checked_add(ms)
        {
            if open > 0 {
                reasons.insert("open_events");
            }
            if add_partition(&mut totals, metric, ms).is_some() {
                attribution_samples += 1;
                partition_ms += ms;
            }
            if engine_row(metric) {
                engine_samples += 1;
                engine_ms += ms;
            }
            samples += 1;
            elapsed = next_elapsed;
            observed += n;
            expected += m;
        }
    }
    let mean = (samples > 0).then_some(elapsed as f64 / samples as f64);
    let coverage = (expected > 0).then_some(observed as f64 / expected as f64);
    // All valid durations stay in the denominator, even without a partition.
    let attributed = partition_ms - totals.get("unknown").copied().unwrap_or_default();
    let unknown = elapsed - attributed;
    let wall =
        (elapsed > 0 && attribution_samples > 0).then_some(attributed as f64 / elapsed as f64);
    if samples == 0 {
        reasons.insert("no_samples");
    }
    if rows.len() != samples {
        reasons.insert("missing_or_invalid_events");
    }
    if observed < expected {
        reasons.insert("event_gap");
    }
    if samples > attribution_samples {
        reasons.insert("missing_or_invalid_partition");
    }
    if elapsed == 0 && samples > 0 {
        reasons.insert("zero_elapsed");
    }
    if unknown > 0 {
        reasons.insert("unattributed_wall_time");
    }
    json!({"samples":samples,"unknown":rows.len()-samples,"coverage":coverage,"event_coverage":coverage,
        "mean_ms":mean,"elapsed_ms":(samples>0).then_some(elapsed),
        "wall_time_coverage":wall,"attributed_ms":(attribution_samples>0).then_some(attributed),
        "unknown_ms":(samples>0).then_some(unknown),"reasons":reasons,
        "engine_status":if engine_samples>0 {"observed"}else{"no_engine_samples"},
        "engine_samples":engine_samples,"engine_mean_ms":(engine_samples>0).then_some(engine_ms as f64/engine_samples as f64),
        "attribution_samples":attribution_samples,"context_delivery":super::delivery::summary(rows),
        "exclusive_wall_ms":(attribution_samples > 0).then_some(totals)})
}
