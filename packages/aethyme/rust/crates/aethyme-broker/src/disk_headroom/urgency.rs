//! How urgent a sweep is for the free space left.

use super::*;

impl SweepUrgency {
    /// Budget multiplier. Under pressure a minute of deletion is cheap next to
    /// a gate that will not run at all.
    pub fn budget_scale(self) -> u64 {
        match self {
            Self::Routine => 1,
            Self::Pressured => 12,
        }
    }

    /// Interval divisor. Hourly under pressure, daily otherwise.
    pub fn interval_divisor(self) -> i64 {
        match self {
            Self::Routine => 1,
            Self::Pressured => 24,
        }
    }
}

/// Classify current headroom for `path`.
///
/// Unknown headroom stays `Routine` for the same reason `refusal` fails open:
/// a failed `statvfs` is not evidence of a full disk, and reacting to it would
/// make an unreadable filesystem look like an emergency.
pub fn sweep_urgency(available: Option<u64>, required: u64) -> SweepUrgency {
    match available {
        Some(available) if available < required => SweepUrgency::Pressured,
        _ => SweepUrgency::Routine,
    }
}

/// Classify pressure against both limits a gate refuses at.
pub(crate) fn sweep_urgency_with_inodes(
    available_bytes: Option<u64>,
    required_bytes: u64,
    available_inodes: Option<u64>,
    required_inodes: u64,
) -> SweepUrgency {
    if sweep_urgency(available_bytes, required_bytes) == SweepUrgency::Pressured
        || sweep_urgency(available_inodes, required_inodes) == SweepUrgency::Pressured
    {
        SweepUrgency::Pressured
    } else {
        SweepUrgency::Routine
    }
}
