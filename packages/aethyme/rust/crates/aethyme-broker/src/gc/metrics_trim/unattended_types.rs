//! Row counts and the outcome of an unattended trim.

use super::*;

/// Rows a trim examined, by verdict.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in super::super) struct RowCounts {
    pub(in super::super) removed: u64,
    pub(in super::super) kept: u64,
}

impl RowCounts {
    /// Count `line` and say whether it is kept: the reviewed trim's rule,
    /// so a malformed or timestamp-free line is kept. `newest` tracks the
    /// latest `ts` seen.
    pub(super) fn keep(&mut self, line: &[u8], cutoff: i64, newest: &mut Option<i64>) -> bool {
        let (expired, timestamp) = metric_row_verdict(line, cutoff);
        if let Some(timestamp) = timestamp {
            *newest = Some(newest.map_or(timestamp, |seen| seen.max(timestamp)));
        }
        if expired {
            self.removed = self.removed.saturating_add(1);
            false
        } else {
            self.kept = self.kept.saturating_add(1);
            true
        }
    }
}

/// What one unattended trim did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum UnattendedTrim {
    /// The trim ran to an outcome. `rows` counts what it examined; rows are
    /// removed only when `outcome` is [`MetricsTrim::Trimmed`].
    Finished {
        outcome: MetricsTrim,
        rows: RowCounts,
    },
    /// Staging ran out of its budget at log offset `bytes_scanned` (counting
    /// what earlier attempts staged when this one resumed); the log is
    /// unchanged. `resume` is where the next attempt continues, its staged
    /// temporary kept; `None` when nothing was staged. Boxed: the record is
    /// several times larger than every other variant.
    BudgetExhausted {
        bytes_scanned: u64,
        resume: Option<Box<StagingResume>>,
    },
    /// Every row with a timestamp is older than the cutoff, newest included:
    /// the clock is suspect (or the repository has been idle for the whole
    /// retention window), so nothing was removed.
    ClockSuspect {
        cutoff: i64,
        newest_row_ts: i64,
        rows: RowCounts,
    },
    /// Without inode numbers (non-Unix) staging cannot prove the log was
    /// not replaced before publishing, so the unattended trim does not run;
    /// the reviewed `gc apply` still trims there.
    Unsupported,
}

impl UnattendedTrim {
    /// How long until the next unattended trim (ms).
    pub(in super::super) fn next_due_in_ms(&self) -> i64 {
        match self {
            Self::Finished {
                outcome:
                    MetricsTrim::Trimmed { .. }
                    | MetricsTrim::NothingExpired { .. }
                    | MetricsTrim::Missing,
                ..
            }
            | Self::ClockSuspect { .. }
            | Self::Unsupported => UNATTENDED_TRIM_INTERVAL_MS,
            Self::BudgetExhausted {
                resume: Some(_), ..
            } => UNATTENDED_TRIM_RESUME_MS,
            _ => UNATTENDED_TRIM_RETRY_MS,
        }
    }
}
