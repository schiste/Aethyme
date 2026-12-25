//! Budgets and keys of unattended trimming, and when it is due.

use super::*;

/// The longest an unattended trim spends staging. The locked phase after it
/// is bounded by its attempts, the lock wait and the settle period instead.
pub(super) const UNATTENDED_TRIM_BUDGET: Duration = Duration::from_secs(60);

/// The next unattended trim after one that finished (trimmed, nothing
/// expired, or no log): the cutoff moves by a day a day.
pub(super) const UNATTENDED_TRIM_INTERVAL_MS: i64 = 24 * 60 * 60 * 1_000;

/// The next unattended trim after one that did not finish.
pub(super) const UNATTENDED_TRIM_RETRY_MS: i64 = 30 * 60 * 1_000;

/// The next unattended trim after staging ran out of budget and recorded
/// where to resume: the next retirement run, since its progress is kept.
pub(super) const UNATTENDED_TRIM_RESUME_MS: i64 = 0;

/// Broker meta key: the epoch ms at or after which the next unattended trim
/// runs.
pub(crate) const UNATTENDED_TRIM_NEXT_DUE_KEY: &str = "command_metrics_trim.next_due_at_ms";

/// Broker meta key: where the next unattended trim resumes staging (a JSON
/// [`StagingResume`]), or empty when it starts over.
pub(crate) const UNATTENDED_TRIM_RESUME_KEY: &str = "command_metrics_trim.resume";

/// How long a resume record spares its temporary, counted from when the
/// record was written (every attempt that runs out of budget rewrites it).
/// Past this the record no longer resumes or spares anything: it is cleared
/// and its temporary removed, so a temporary is never kept indefinitely
/// once unattended trims stop running.
pub(in super::super) const RESUME_SPARE_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1_000;

/// A resume record fingerprints this many bytes from the log's start and as
/// many ending at the offset reached, so a log whose inode number was reused
/// by another file is not mistaken for the one staged.
pub(super) const RESUME_FINGERPRINT_BYTES: u64 = 64 * 1024;

/// The least staging budget worth starting a trim with; with less left in
/// the retirement run, the trim waits for a later run.
pub(super) const UNATTENDED_TRIM_MIN_BUDGET: Duration = Duration::from_secs(5);

/// A trim temporary modified more recently than this may be an unattended
/// trim's staging in progress (it writes at least every buffer's worth), so
/// no sweep removes it: the staging budget and a margin.
pub(super) const STALE_TEMPORARY_MIN_AGE: Duration = Duration::from_secs(120);

/// Staging reads and writes through buffers this large.
pub(super) const STAGE_BUFFER_BYTES: usize = 1024 * 1024;

/// Staging checks its deadline once per this many rows.
pub(super) const STAGE_DEADLINE_CHECK_ROWS: u64 = 4_096;

/// Whether an unattended trim is due: never run, its next due time reached,
/// or that time more than one interval ahead (the clock went back).
pub(in super::super) fn unattended_trim_due(next_due_ms: Option<i64>, now_ms: i64) -> bool {
    next_due_ms.is_none_or(|next| {
        now_ms >= next || next.saturating_sub(now_ms) > UNATTENDED_TRIM_INTERVAL_MS
    })
}
