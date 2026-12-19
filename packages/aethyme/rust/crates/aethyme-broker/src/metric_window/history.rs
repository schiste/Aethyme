use super::{ROW_LIMIT, Series, Window};
use serde_json::{Map, Value};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const BYTE_LIMIT: u64 = 8 * 1024 * 1024;

pub(crate) fn read(
    path: &Path,
    window: Window,
    stats: &mut Series,
    observe: impl FnMut(&Map<String, Value>),
) -> Value {
    let _span = crate::phase_telemetry::span("metrics_command_history");
    let started = std::time::Instant::now();
    let result = match tail(path, BYTE_LIMIT, stats) {
        Ok(bytes) => fold(&bytes, window, stats, observe),
        Err(error) => {
            stats.unavailable = Some(if error.kind() == std::io::ErrorKind::NotFound {
                "missing"
            } else {
                "unreadable"
            });
            Value::Array(Vec::new())
        }
    };
    stats.read_us = started.elapsed().as_micros();
    result
}

fn tail(path: &Path, limit: u64, stats: &mut Series) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let offset = len.saturating_sub(limit);
    // Inspect the previous byte to retain the first complete line on an exact split.
    let start = offset.saturating_sub(1);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.take(len - start).read_to_end(&mut buf)?;
    stats.bytes = Some(buf.len() as u64);
    stats.truncated = offset > 0 || (buf.len() as u64) < len - start;
    if offset > 0 {
        let discard = buf
            .iter()
            .position(|b| *b == b'\n')
            .map_or(buf.len(), |i| i + 1);
        buf.drain(..discard);
    }
    Ok(buf)
}

fn fold(
    bytes: &[u8],
    window: Window,
    stats: &mut Series,
    observe: impl FnMut(&Map<String, Value>),
) -> Value {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    if bytes.is_empty() {
        return Value::Array(Vec::new());
    }
    let mut lines = bytes.rsplit(|b| *b == b'\n');
    let recent: Vec<_> = lines.by_ref().take(ROW_LIMIT).collect();
    stats.truncated |= lines.next().is_some();
    let rows = recent.into_iter().rev().filter_map(|line| {
        stats.scanned += 1;
        let Ok(mut row) = serde_json::from_slice::<Map<String, Value>>(line) else {
            stats.invalid += 1;
            return None;
        };
        let Some(ts) = row.get("ts").and_then(Value::as_i64) else {
            stats.invalid += 1;
            return None;
        };
        if !(window.from_ms..window.until_ms).contains(&ts) {
            stats.excluded += 1;
            return None;
        }
        if !valid(&row) {
            stats.invalid += 1;
            return None;
        }
        if row
            .get("aethyme_version")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
        {
            stats.unattributed += 1;
            row.remove("aethyme_version");
        }
        stats.include(ts);
        Some(row)
    });
    crate::scoreboard::summarize_rows(rows, observe)
}

fn valid(row: &Map<String, Value>) -> bool {
    // Bound additions even for corrupt input at the row cap.
    let measure = |v: &Value| {
        v.as_u64()
            .is_some_and(|n| n <= i64::MAX as u64 / ROW_LIMIT as u64)
    };
    row.get("command")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
        && row.get("duration_ms").is_some_and(measure)
        && row
            .get("exit")
            .and_then(Value::as_u64)
            .is_some_and(|n| n <= 255)
        && row.get("output_bytes").is_none_or(measure)
        && row
            .get("phase_timings_ms")
            .is_none_or(|p| p.as_object().is_some_and(|m| m.values().all(measure)))
}
