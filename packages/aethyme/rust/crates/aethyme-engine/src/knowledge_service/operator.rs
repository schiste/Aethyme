use super::*;
use std::io::{Read, Seek, SeekFrom};

pub(super) fn monitor(root: &Path, r: &Request) -> Value {
    let _span = crate::phase_spans::span("knowledge_monitor");
    let Ok(snapshot) = store::load(root) else {
        return error("unavailable");
    };
    if snapshot.revision != r.revision {
        return error("stale");
    }
    let (result, partial) = if r.operation == "health" {
        let result = crate::explore::knowledge::health(&snapshot);
        let partial = result["reasons"].as_array().is_none_or(|a| !a.is_empty());
        (result, partial)
    } else {
        let rows = window(root).unwrap_or_default();
        let mid = rows.len() / 2;
        let a = aggregate(&rows[..mid]);
        let b = aggregate(&rows[mid..]);
        let delta = a["mean_ms"]
            .as_f64()
            .zip(b["mean_ms"].as_f64())
            .map(|(a, b)| b - a);
        let partial = delta.is_none()
            || a["unknown"] != 0
            || b["unknown"] != 0
            || a["attribution_samples"] != a["samples"]
            || b["attribution_samples"] != b["samples"];
        (
            json!({"baseline":a,"candidate":b,"delta_ms":delta}),
            partial,
        )
    };
    json!({"schema_version":1,"ok":true,"revision":snapshot.revision,"status":if partial{"partial"}else{"ok"},"next_cursor":null,"result":result})
}

/// Read the tail only. Never return user labels, session identifiers or raw rows.
fn window(root: &Path) -> Option<Vec<Value>> {
    let path = root
        .canonicalize()
        .ok()?
        .join(".aethyme/logs/command-metrics.jsonl");
    if path.canonicalize().ok()? != path || !path.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let offset = file.metadata().ok()?.len().saturating_sub(256 * 1024);
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(256 * 1024).read_to_end(&mut bytes).ok()?;
    let bytes = if offset > 0 {
        &bytes[bytes.iter().position(|b| *b == b'\n')? + 1..]
    } else {
        &bytes[..]
    };
    let mut rows: Vec<_> = bytes
        .split(|&b| b == b'\n')
        .rev()
        .filter(|s| !s.is_empty())
        .take(128)
        .map(|s| serde_json::from_slice::<Value>(s).unwrap_or_default())
        .collect();
    rows.reverse();
    Some(rows)
}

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

fn aggregate(rows: &[Value]) -> Value {
    let mut observed = 0u64;
    let mut expected = 0u64;
    let mut samples = 0;
    let mut elapsed = 0.0;
    let mut totals = std::collections::BTreeMap::new();
    let mut attribution_samples = 0usize;
    for metric in rows {
        let row = &metric["knowledge_coverage"];
        if row["schema_version"] == 1
            && let (Some(ms), Some(n), Some(m)) = (
                row["duration_ms"].as_u64(),
                row["observed"].as_u64(),
                row["expected"].as_u64(),
            )
            && matches!(m, 2 | 4)
            && n <= m
        {
            if add_partition(&mut totals, metric, ms).is_some() {
                attribution_samples += 1;
            }
            samples += 1;
            elapsed += ms as f64;
            observed += n;
            expected += m;
        }
    }
    let mean = (samples > 0).then(|| elapsed / samples as f64);
    let coverage = (expected > 0).then(|| observed as f64 / expected as f64);
    json!({"samples":samples,"unknown":rows.len()-samples,"coverage":coverage,"mean_ms":mean,
        "attribution_samples":attribution_samples,
        "exclusive_wall_ms":(attribution_samples > 0).then_some(totals)})
}

#[cfg(test)]
#[test]
fn omissions_are_unknown() {
    let result = aggregate(&[
        Value::Null,
        json!({"knowledge_coverage":{"schema_version":1,"duration_ms":100,"expected":4,"observed":2,"secret":"not returned"}}),
    ]);
    assert_eq!(
        result,
        json!({"samples":1,"unknown":1,"coverage":0.5,"mean_ms":100.0,"attribution_samples":0,"exclusive_wall_ms":null})
    );
    assert!(aggregate(&[])["coverage"].is_null());
}

#[cfg(test)]
fn metric() -> Value {
    json!({"duration_ms":10,"knowledge_coverage":{"schema_version":1,"duration_ms":10,"observed":2,"expected":2},
        "latency_attribution":{"schema_version":1,"elapsed_ms":10,"censored_spans":0,"dropped_spans":0,
            "critical_path_intervals":[{"operation":"private"}],"exclusive_wall_ms":{"git":8,"unknown":2}}})
}

#[cfg(test)]
#[test]
fn partitions_are_sparse_and_do_not_disclose_dimensions() {
    let mut idle = metric();
    idle["latency_attribution"]["exclusive_wall_ms"] = json!({"unknown":10});
    let result = aggregate(&[metric(), idle, metric()]);
    assert_eq!(result["attribution_samples"], 3);
    assert_eq!(result["exclusive_wall_ms"], json!({"git":16,"unknown":14}));
    assert!(!result.to_string().contains("private"));
}

#[cfg(test)]
#[test]
fn reject_invalid_partitions_without_losing_coverage_or_leaking_partial_totals() {
    for (path, value) in [
        ("/duration_ms", json!(9)),
        ("/latency_attribution/schema_version", json!(2)),
        ("/latency_attribution/elapsed_ms", json!(9)),
        ("/latency_attribution/censored_spans", json!(1)),
        ("/latency_attribution/dropped_spans", Value::Null),
        ("/latency_attribution/dropped_spans", json!(1)),
        (
            "/latency_attribution/exclusive_wall_ms",
            json!({"private":9,"unknown":1}),
        ),
        ("/latency_attribution/exclusive_wall_ms", json!({"git":10})),
        (
            "/latency_attribution/exclusive_wall_ms",
            json!({"git":u64::MAX,"unknown":11}),
        ),
        ("/latency_attribution/exclusive_wall_ms/unknown", json!(1)),
    ] {
        let mut bad = metric();
        *bad.pointer_mut(path).unwrap() = value;
        let result = aggregate(&[metric(), bad]);
        assert_eq!(result["samples"], 2);
        assert_eq!(result["attribution_samples"], 1, "{path}");
        assert_eq!(result["exclusive_wall_ms"], json!({"git":8,"unknown":2}));
    }
}
