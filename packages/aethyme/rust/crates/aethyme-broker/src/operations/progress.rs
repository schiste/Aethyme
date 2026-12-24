//! Progress files and events.

use super::*;

pub(super) fn consume_progress_file(
    path: &Path,
    consumed: &mut usize,
    state: &Arc<Mutex<OperationHeartbeatState>>,
) {
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    if bytes.len() < *consumed {
        *consumed = 0;
    }
    let Some(last_newline) = bytes.iter().rposition(|byte| *byte == b'\n') else {
        return;
    };
    let complete_end = last_newline + 1;
    if complete_end <= *consumed {
        return;
    }
    // Returning here without advancing `consumed` would re-read the same
    // bytes on every tick and never get past them, freezing progress for the
    // rest of the run while valid lines keep arriving behind the bad one. A
    // gate echoing a non-UTF-8 path is enough to trigger it, so the undecodable
    // bytes are replaced rather than allowed to stop the stream.
    let text = String::from_utf8_lossy(&bytes[*consumed..complete_end]);
    let text = text.as_ref();
    for line in text.lines() {
        let value = serde_json::from_str::<serde_json::Value>(line).ok();
        let message = value
            .as_ref()
            .and_then(|value| value.get("message"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| (!line.trim().is_empty()).then_some(line.trim()));
        let Some(message) = message else {
            continue;
        };
        if let Ok(mut state) = state.lock() {
            state.progress = message.to_owned();
            state.last_progress_at = unix_now_ms();
            if let Some(phase) = value
                .as_ref()
                .and_then(|value| value.get("phase"))
                .and_then(serde_json::Value::as_str)
            {
                state.phase = phase.to_owned();
            }
        }
    }
    *consumed = complete_end;
}

pub(super) fn append_progress_event(path: &Path, message: &str, phase: Option<&str>) {
    let event = json!({
        "schema_version": 1,
        "message": message,
        "phase": phase,
        "ts": unix_now_ms(),
    });
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = writeln!(file, "{event}");
}
