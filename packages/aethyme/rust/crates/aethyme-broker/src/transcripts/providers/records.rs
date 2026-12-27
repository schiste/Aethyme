//! What a transcript's own records say.

use super::*;

/// Milliseconds since the epoch of a file's modification time.
pub(crate) fn modified_ms(metadata: &fs::Metadata) -> Option<i64> {
    let modified = metadata.modified().ok()?;
    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// The working directory a transcript's first lines record (`cwd` at the top
/// level, or under `payload` for Codex's `session_meta`).
pub(crate) fn transcript_cwd(path: &Path) -> Option<PathBuf> {
    let file = fs::File::open(path).ok()?;
    let reader = BufReader::new(file.take(CWD_PROBE_BYTES));
    for line in reader.lines().take(CWD_PROBE_LINES) {
        let Ok(line) = line else { break };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let cwd = value
            .get("cwd")
            .or_else(|| value.get("payload").and_then(|payload| payload.get("cwd")))
            .and_then(serde_json::Value::as_str);
        if let Some(cwd) = cwd {
            let cwd = PathBuf::from(cwd);
            if cwd.is_absolute() {
                return Some(cwd);
            }
        }
    }
    None
}

/// The newest `timestamp` (RFC 3339, UTC) among the complete records in the
/// last [`RECORD_TAIL_BYTES`] of a transcript, in milliseconds. Only the tail
/// is read, never following a symbolic link, and nothing read is kept. `None`
/// when the tail holds no complete timestamped record (a record longer than
/// the tail, say): the modification time then stands alone.
pub(crate) fn last_record_ms(path: &Path) -> Option<i64> {
    use std::io::{Seek as _, SeekFrom};
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    let length = file.metadata().ok()?.len();
    let start = length.saturating_sub(RECORD_TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::new();
    file.take(RECORD_TAIL_BYTES).read_to_end(&mut tail).ok()?;
    let mut lines = tail.split(|byte| *byte == b'\n');
    if start > 0 {
        // The first line of a tail that starts mid-file is partial.
        lines.next();
    }
    lines.filter_map(record_timestamp_ms).max()
}

/// The top-level `timestamp` of one JSON record.
fn record_timestamp_ms(line: &[u8]) -> Option<i64> {
    if line.is_empty() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(line).ok()?;
    value
        .get("timestamp")
        .and_then(serde_json::Value::as_str)
        .and_then(crate::pr_watch::parse_iso8601_utc_ms)
}
