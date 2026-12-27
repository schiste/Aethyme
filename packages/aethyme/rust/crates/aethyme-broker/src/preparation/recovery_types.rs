//! Limits and stops of rotation recovery.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// How long one recovery slice may run before the lease is renewed and the
/// slice's progress is judged.
pub(super) const SHARED_CACHE_RECOVERY_SLICE: Duration = Duration::from_secs(5);

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Ceiling on one recovery call. Recovery continues past a slice only while
/// slices keep unlinking entries, and never beyond this.
pub(super) const SHARED_CACHE_RECOVERY_MAX_TOTAL: Duration = Duration::from_secs(600);

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Bounds on the read-only count of what remains after incomplete recovery.
pub(super) const SHARED_CACHE_RECOVERY_REMAINING_MAX_ENTRIES: usize = 100_000;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) const SHARED_CACHE_RECOVERY_REMAINING_MAX_ELAPSED: Duration = Duration::from_secs(1);

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Copy)]
pub(super) struct SharedCacheRecoveryLimits {
    pub(super) slice: Duration,
    pub(super) max_total: Duration,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Default for SharedCacheRecoveryLimits {
    fn default() -> Self {
        Self {
            slice: SHARED_CACHE_RECOVERY_SLICE,
            max_total: SHARED_CACHE_RECOVERY_MAX_TOTAL,
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug)]
pub(super) enum RotationRecoveryStop {
    /// The lease renewal or storage check failed; reported unchanged.
    Heartbeat(PreparationError),
    Incomplete(RotationRecoveryIncomplete),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug)]
pub(super) struct RotationRecoveryIncomplete {
    pub(super) entries_reclaimed: usize,
    pub(super) slices: usize,
    pub(super) elapsed: Duration,
    pub(super) reason: RotationRecoveryStopReason,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug)]
pub(super) enum RotationRecoveryStopReason {
    /// A slice ran out of time without unlinking anything.
    NoProgress(std::io::Error),
    /// Slices were progressing, but the call reached its overall ceiling.
    TotalLimit(std::io::Error, Duration),
    /// Recovery refused or failed for a reason other than time.
    Failed(std::io::Error),
    /// Recovery returned without error and without completing.
    Stopped,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg(any(target_os = "linux", target_os = "macos"))]
impl std::fmt::Display for RotationRecoveryStopReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoProgress(source) => {
                write!(
                    formatter,
                    "{source}, and the last recovery slice unlinked nothing"
                )
            }
            Self::TotalLimit(source, limit) => write!(
                formatter,
                "{source}, and this attempt reached its {}s recovery limit",
                limit.as_secs()
            ),
            Self::Failed(source) => source.fmt(formatter),
            Self::Stopped => formatter.write_str("recovery stopped before completing"),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl RotationRecoveryIncomplete {
    pub(super) fn describe(&self, remaining: &str) -> String {
        let reason = &self.reason;
        format!(
            "shared-cache rotation recovery is incomplete after unlinking {} filesystem entries \
             in {} recovery slice(s) over {:.1}s: {reason}; progress is kept between attempts \
             (unlinked entries stay removed, so a retry resumes on what remains); {remaining}",
            self.entries_reclaimed,
            self.slices,
            self.elapsed.as_secs_f64(),
        )
    }

    /// [`Self::describe`], followed by the targeted recovery path when a
    /// plain retry cannot clear the stop.
    pub(super) fn refusal_reason(&self, remaining: &str) -> String {
        let mut reason = self.describe(remaining);
        if let Some(next) = rotation_recovery_next_action(&self.reason) {
            reason.push_str("; next: ");
            reason.push_str(next);
        }
        reason
    }
}
