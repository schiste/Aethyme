mod delivery;
mod measurements;
mod quality;
mod requests;
use super::*;
use measurements::aggregate;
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
        let registered = meter::main_root(root);
        let root = registered.as_path();
        let (mut result, partial) = comparison(window(root).as_deref());
        result["offline_quality"] = quality::read(root);
        let invalid = result["offline_quality"]["status"] == "unavailable";
        (result, partial || invalid)
    };
    json!({"schema_version":1,"ok":true,"revision":snapshot.revision,"status":if partial{"partial"}else{"ok"},"next_cursor":null,"result":result})
}

fn comparison(rows: Option<&[Value]>) -> (Value, bool) {
    let absent = rows.is_none();
    let rows = rows.unwrap_or_default();
    let (a, b) = rows.split_at(rows.len() / 2);
    let baseline = aggregate(a);
    let candidate = aggregate(b);
    let delta = baseline["mean_ms"]
        .as_f64()
        .zip(candidate["mean_ms"].as_f64())
        .map(|(a, b)| b - a);
    let partial = [&baseline, &candidate]
        .iter()
        .any(|w| w["reasons"].as_array().is_none_or(|v| !v.is_empty()));
    (
        json!({"knowledge_requests":requests::summary(rows),"baseline":baseline,"candidate":candidate,"delta_ms":delta,
       "log_status": if absent {"unavailable"} else if rows.is_empty() {"empty"} else {"observed"}}),
        partial,
    )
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

#[cfg(test)]
mod tests;
