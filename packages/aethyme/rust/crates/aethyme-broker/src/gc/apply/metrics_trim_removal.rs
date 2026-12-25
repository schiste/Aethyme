//! Trimming the reviewed metrics log.

use super::*;

/// Trim the command metrics log to the reviewed cutoff. The reviewed thing is
/// "drop rows older than the cutoff", which the digest binds through the age
/// anchor and `command_metrics_days`; the plan's hashes describe the bytes it
/// saw and are not compared, because every command appends a row. Journals
/// written before this rule carry the same candidate and resume the same way.
/// `spare` is an unattended trim's resumable temporary, which this trim's
/// stale-temporary sweep keeps.
pub(in super::super) fn trim_reviewed_metrics_log(
    main_root: &Path,
    path: &Path,
    candidate: &GcFileCandidate,
    cutoff: i64,
    spare: Option<&Path>,
) -> GcFileStep {
    use metrics_trim::MetricsTrim;

    if candidate.path != crate::retention::COMMAND_METRICS_LOG {
        crate::phase_telemetry::add("gc_file_skipped_drifted", Duration::ZERO);
        return GcFileStep::Skipped {
            reason: "GC rewrites only the command metrics log; this rewrite was retained".into(),
        };
    }
    let outcome = match metrics_trim::trim_expired_rows(main_root, path, cutoff, spare) {
        Ok(outcome) => outcome,
        Err(error) => {
            return GcFileStep::Stopped {
                failure: format!("{}: {error}", candidate.path),
            };
        }
    };
    let (attempts, stale_temporaries) = match &outcome {
        MetricsTrim::Trimmed {
            attempts,
            stale_temporaries_removed,
            ..
        }
        | MetricsTrim::NothingExpired {
            attempts,
            stale_temporaries_removed,
        } => (*attempts, *stale_temporaries_removed),
        MetricsTrim::SkippedConcurrentAppend { attempts } => (*attempts, 0),
        MetricsTrim::Missing | MetricsTrim::LockUnavailable(_) | MetricsTrim::Refused(_) => (1, 0),
    };
    for _ in 1..attempts {
        crate::phase_telemetry::add("gc_metrics_trim_retried", Duration::ZERO);
    }
    for _ in 0..stale_temporaries {
        crate::phase_telemetry::add("gc_metrics_trim_stale_temporary_removed", Duration::ZERO);
    }
    match outcome {
        MetricsTrim::Trimmed {
            bytes_before,
            bytes_after,
            recovered_tail_bytes,
            ..
        } => {
            if recovered_tail_bytes > 0 {
                crate::phase_telemetry::add("gc_metrics_trim_tail_recovered", Duration::ZERO);
            }
            GcFileStep::Completed {
                reclaimed_bytes: bytes_before.saturating_sub(bytes_after),
            }
        }
        MetricsTrim::NothingExpired { .. } | MetricsTrim::Missing => {
            GcFileStep::Completed { reclaimed_bytes: 0 }
        }
        MetricsTrim::SkippedConcurrentAppend { attempts } => {
            crate::phase_telemetry::add(
                "gc_metrics_trim_skipped_concurrent_append",
                Duration::ZERO,
            );
            GcFileStep::Skipped {
                reason: format!(
                    "rows were appended concurrently on each of {attempts} attempts; nothing was removed or lost, and the next GC plan proposes this trim again"
                ),
            }
        }
        // Skipped, not stopped: a lock that cannot be taken here will not be
        // takeable on the next run either, and must not pin the journal.
        MetricsTrim::LockUnavailable(reason) => {
            crate::phase_telemetry::add("gc_metrics_trim_lock_unavailable", Duration::ZERO);
            GcFileStep::Skipped { reason }
        }
        MetricsTrim::Refused(reason) => {
            crate::phase_telemetry::add("gc_file_skipped_drifted", Duration::ZERO);
            GcFileStep::Skipped { reason }
        }
    }
}
