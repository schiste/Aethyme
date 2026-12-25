//! Recording an unattended trim.

use super::*;

/// Record one unattended trim's outcome in the command's telemetry.
/// `resumed_from_bytes` is the log offset staging resumed from (0 when it
/// started from the first byte).
pub(super) fn record_unattended_trim(
    result: &io::Result<UnattendedTrim>,
    resumed_from_bytes: u64,
    elapsed: Duration,
) {
    let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    let add = |name| crate::phase_telemetry::add(name, Duration::ZERO);
    let mut fields = serde_json::Map::new();
    fields.insert("elapsed_ms".into(), elapsed_ms.into());
    fields.insert("resumed_from_bytes".into(), resumed_from_bytes.into());
    if resumed_from_bytes > 0 {
        add("command_metrics_trim_resumed");
    }
    let outcome = match result {
        Err(_) => {
            add("command_metrics_trim_failed");
            "failed"
        }
        Ok(UnattendedTrim::BudgetExhausted {
            bytes_scanned,
            resume,
        }) => {
            add("command_metrics_trim_budget_exhausted");
            fields.insert("bytes_scanned".into(), (*bytes_scanned).into());
            fields.insert("resume_recorded".into(), resume.is_some().into());
            "budget_exhausted"
        }
        Ok(UnattendedTrim::ClockSuspect {
            cutoff,
            newest_row_ts,
            rows,
        }) => {
            add("command_metrics_trim_clock_suspect");
            fields.insert("rows_expired".into(), rows.removed.into());
            fields.insert("rows_kept".into(), rows.kept.into());
            fields.insert("rows_removed".into(), 0_u64.into());
            fields.insert("cutoff_ms".into(), (*cutoff).into());
            fields.insert("newest_row_ts".into(), (*newest_row_ts).into());
            "clock_suspect"
        }
        Ok(UnattendedTrim::Unsupported) => {
            add("command_metrics_trim_unsupported");
            "unsupported"
        }
        Ok(UnattendedTrim::Finished { outcome, rows }) => {
            let trimmed = matches!(outcome, MetricsTrim::Trimmed { .. });
            fields.insert("rows_expired".into(), rows.removed.into());
            fields.insert("rows_kept".into(), rows.kept.into());
            let removed = if trimmed { rows.removed } else { 0 };
            fields.insert("rows_removed".into(), removed.into());
            match outcome {
                MetricsTrim::Trimmed {
                    bytes_before,
                    bytes_after,
                    attempts,
                    recovered_tail_bytes,
                    stale_temporaries_removed,
                } => {
                    add("command_metrics_trim_trimmed");
                    if *recovered_tail_bytes > 0 {
                        add("command_metrics_trim_tail_recovered");
                    }
                    fields.insert("bytes_before".into(), (*bytes_before).into());
                    fields.insert("bytes_after".into(), (*bytes_after).into());
                    fields.insert("attempts".into(), (*attempts).into());
                    fields.insert(
                        "recovered_tail_bytes".into(),
                        (*recovered_tail_bytes).into(),
                    );
                    fields.insert(
                        "stale_temporaries_removed".into(),
                        (*stale_temporaries_removed).into(),
                    );
                    "trimmed"
                }
                MetricsTrim::NothingExpired { .. } => {
                    add("command_metrics_trim_nothing_expired");
                    "nothing_expired"
                }
                MetricsTrim::Missing => {
                    add("command_metrics_trim_missing");
                    "missing"
                }
                MetricsTrim::SkippedConcurrentAppend { attempts } => {
                    add("command_metrics_trim_skipped_concurrent_append");
                    fields.insert("attempts".into(), (*attempts).into());
                    "skipped_concurrent_append"
                }
                MetricsTrim::LockUnavailable(_) => {
                    add("command_metrics_trim_lock_unavailable");
                    "lock_unavailable"
                }
                MetricsTrim::Refused(_) => {
                    add("command_metrics_trim_refused");
                    "refused"
                }
            }
        }
    };
    fields.insert("outcome".into(), outcome.into());
    crate::phase_telemetry::attach("command_metrics_trim", serde_json::Value::Object(fields));
}
