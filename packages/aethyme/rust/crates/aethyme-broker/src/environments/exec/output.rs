//! Receipts and hook log text.

use super::{RECEIPT_MAX_BYTES, RECEIPT_PREFIX};
use crate::environments::logs::{open_for_append, stamp_markers, tail};
use serde_json::Value;
use std::io::Write as _;
use std::path::Path;

/// The last `AETHYME_RECEIPT {json}` line, which must be a JSON object of at
/// most [`RECEIPT_MAX_BYTES`].
pub fn parse_receipt(stdout: &str) -> Result<Option<Value>, String> {
    let Some(line) = stdout
        .lines()
        .rev()
        .find_map(|line| line.trim_end().strip_prefix(RECEIPT_PREFIX))
    else {
        return Ok(None);
    };
    if line.len() > RECEIPT_MAX_BYTES {
        return Err(format!("{} bytes exceeds {RECEIPT_MAX_BYTES}", line.len()));
    }
    let value: Value = serde_json::from_str(line).map_err(|error| error.to_string())?;
    if !value.is_object() {
        return Err("a receipt must be a JSON object".into());
    }
    Ok(Some(value))
}

/// Log what a hook printed before it was stopped, so a timeout or
/// preemption still leaves the hook's own output to read.
pub(super) fn append_partial_output(
    log: &Path,
    label: &str,
    partial: &crate::bounded_output::PartialOutput,
) {
    append_log(
        log,
        &format!(
            "[aethyme] {label}: output before it was stopped:\n{}{}",
            String::from_utf8_lossy(&partial.stdout),
            String::from_utf8_lossy(&partial.stderr),
        ),
    );
}

/// Append to a log, timestamping Aethyme's own `[aethyme]` lines (#1522).
pub(crate) fn append_log(log: &Path, text: &str) {
    let text = stamp_markers(text, super::super::activity::now_ms());
    let result = open_for_append(log).and_then(|mut file| file.write_all(text.as_bytes()));
    crate::warn_unrecorded("append environment log", result);
}

pub(crate) fn log_tail(log: &Path) -> String {
    tail(log, 20).unwrap_or_default().join("\n")
}
