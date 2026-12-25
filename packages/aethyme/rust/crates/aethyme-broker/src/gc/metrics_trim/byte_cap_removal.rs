//! Trimming the command log to its byte cap.

use super::*;

/// The size the unattended trim keeps the log under, once the age rule has
/// run: a log larger than this after it is cut to
/// [`COMMAND_METRICS_TARGET_BYTES`]. Retention by age alone let a busy
/// repository's log reach 835 MB (538,000 rows) inside the window. A fixed
/// value, not a `[retention]` field: the policy's bytes are part of every
/// plan's authorization digest, so a field would invalidate plans in flight.
pub(in super::super) const COMMAND_METRICS_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// What the byte cap cuts the log down to, below the cap so the next day's
/// appends do not put it straight back over.
pub(in super::super) const COMMAND_METRICS_TARGET_BYTES: u64 = 192 * 1024 * 1024;

/// The cutoff that keeps about `target_bytes` of the log's newest rows: the
/// `ts` of the first row that starts at or after `len - target_bytes`. Rows
/// are appended in time order, so this is a seek, not a scan. `None` when the
/// log is within `target_bytes`, or no timestamped row follows the seek
/// point. Rows sharing the cutoff's `ts`, and lines without a timestamp, are
/// kept by the row rule, so the result can slightly exceed the target.
pub(in super::super) fn byte_cap_cutoff(path: &Path, target_bytes: u64) -> io::Result<Option<i64>> {
    let mut file = match open_regular_file_nonblocking(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => return Ok(None),
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    if len <= target_bytes {
        return Ok(None);
    }
    let start = len - target_bytes;
    file.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    // The seek usually lands inside a row; that partial row is skipped.
    // Landing exactly on a row start (the byte before is a newline) would
    // skip one whole row, which only keeps a little less than the target.
    reader.read_until(b'\n', &mut line)?;
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(None);
        }
        if line.last() != Some(&b'\n') {
            return Ok(None);
        }
        if let (_, Some(timestamp)) = metric_row_verdict(&line, i64::MAX) {
            return Ok(Some(timestamp));
        }
    }
}

/// The cutoff the byte cap adds to the age rule: when the log is over
/// `max_bytes`, [`byte_cap_cutoff`] for `target_bytes`, else `None`. The
/// trim stages once at the later of this and the age cutoff, so one rewrite
/// does both jobs and a budget that runs out resumes like the age rule's
/// (the log only grows between runs, so a later run's cutoff is never
/// earlier than a recorded one and its staged rows stay valid). When the age
/// rule alone would already bring the log under the cap, this can drop a
/// little more than the cap needs, down to the target.
pub(in super::super) fn byte_cap_cutoff_if_over(
    path: &Path,
    max_bytes: u64,
    target_bytes: u64,
) -> io::Result<Option<i64>> {
    let len = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata.len(),
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if len <= max_bytes {
        return Ok(None);
    }
    let _span = crate::phase_telemetry::span("command_metrics_trim_cap_locate");
    byte_cap_cutoff(path, target_bytes)
}

/// Record the byte cap's part of an unattended trim in the command's
/// telemetry: counters by outcome and a `command_metrics_trim_cap`
/// attachment. `cap_cutoff` is what [`byte_cap_cutoff_if_over`] found;
/// `None` means the log was within the cap. The pass drops the age rule's
/// rows too, so the dropped counts are the whole pass's.
pub(super) fn record_byte_cap_trim(cap_cutoff: Option<i64>, result: &io::Result<UnattendedTrim>) {
    let add = |name| crate::phase_telemetry::add(name, Duration::ZERO);
    let Some(cap_cutoff) = cap_cutoff else {
        add("command_metrics_trim_cap_not_needed");
        return;
    };
    let mut fields = serde_json::Map::new();
    fields.insert("max_bytes".into(), COMMAND_METRICS_MAX_BYTES.into());
    fields.insert("target_bytes".into(), COMMAND_METRICS_TARGET_BYTES.into());
    fields.insert("cap_cutoff_ms".into(), cap_cutoff.into());
    let outcome = match result {
        Err(_) => {
            add("command_metrics_trim_cap_failed");
            "failed"
        }
        Ok(UnattendedTrim::Finished {
            outcome:
                MetricsTrim::Trimmed {
                    bytes_before,
                    bytes_after,
                    ..
                },
            rows,
        }) => {
            add("command_metrics_trim_cap_trimmed");
            fields.insert("bytes_before".into(), (*bytes_before).into());
            fields.insert("bytes_after".into(), (*bytes_after).into());
            fields.insert(
                "cap_pass_bytes_dropped".into(),
                bytes_before.saturating_sub(*bytes_after).into(),
            );
            fields.insert("cap_pass_rows_dropped".into(), rows.removed.into());
            "trimmed"
        }
        Ok(UnattendedTrim::BudgetExhausted { bytes_scanned, .. }) => {
            add("command_metrics_trim_cap_budget_exhausted");
            fields.insert("bytes_scanned".into(), (*bytes_scanned).into());
            "budget_exhausted"
        }
        Ok(_) => {
            add("command_metrics_trim_cap_not_applied");
            "not_applied"
        }
    };
    fields.insert("outcome".into(), outcome.into());
    crate::phase_telemetry::attach(
        "command_metrics_trim_cap",
        serde_json::Value::Object(fields),
    );
}
