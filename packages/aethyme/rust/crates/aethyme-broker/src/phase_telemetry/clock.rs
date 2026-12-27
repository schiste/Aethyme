//! Nanosecond durations and offsets.

use super::*;

pub(super) fn duration_nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

pub(super) fn monotonic_offset_ns(origin: Instant, point: Instant) -> u64 {
    duration_nanos(point.saturating_duration_since(origin))
}
