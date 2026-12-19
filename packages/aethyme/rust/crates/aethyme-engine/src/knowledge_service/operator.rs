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
        let partial = delta.is_none() || a["unknown"] != 0 || b["unknown"] != 0;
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
        .map(|s| {
            serde_json::from_slice::<Value>(s)
                .ok()
                .and_then(|mut v| v.get_mut("knowledge_coverage").map(Value::take))
                .unwrap_or_default()
        })
        .collect();
    rows.reverse();
    Some(rows)
}

fn aggregate(rows: &[Value]) -> Value {
    let mut observed = 0u64;
    let mut expected = 0u64;
    let mut samples = 0;
    let mut elapsed = 0.0;
    for row in rows {
        if row["schema_version"] == 1
            && let (Some(ms), Some(n), Some(m)) = (
                row["duration_ms"].as_u64(),
                row["observed"].as_u64(),
                row["expected"].as_u64(),
            )
            && matches!(m, 2 | 4)
            && n <= m
        {
            samples += 1;
            elapsed += ms as f64;
            observed += n;
            expected += m;
        }
    }
    let mean = (samples > 0).then(|| elapsed / samples as f64);
    let coverage = (expected > 0).then(|| observed as f64 / expected as f64);
    json!({"samples":samples,"unknown":rows.len()-samples,"coverage":coverage,"mean_ms":mean})
}

#[cfg(test)]
#[test]
fn omissions_are_unknown() {
    let result = aggregate(&[
        Value::Null,
        json!({"schema_version":1,"duration_ms":100,"expected":4,"observed":2,"secret":"not returned"}),
    ]);
    assert_eq!(
        result,
        json!({"samples":1,"unknown":1,"coverage":0.5,"mean_ms":100.0})
    );
    assert!(aggregate(&[])["coverage"].is_null());
}
