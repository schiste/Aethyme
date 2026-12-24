//! Bounded bytes per second for unattended archiving.
//!
//! The lane reads at a configured rate with a floor, so it never competes
//! with the work a person or an agent is waiting on and still always makes
//! progress. When the archive volume is below its free-space floor the space
//! is needed now and the lane runs unpaced.

use super::config::MIN_BYTES_PER_SECOND;
use std::time::{Duration, Instant};

mod pacer;

/// The rate for one file: `None` (unpaced) below the free-space floor,
/// otherwise the configured rate clamped to the floor rate.
pub(crate) fn choose_rate(
    configured_bytes_per_second: u64,
    available_bytes: Option<u64>,
    free_space_floor_bytes: u64,
) -> Option<u64> {
    match available_bytes {
        Some(available) if available < free_space_floor_bytes => None,
        _ => Some(configured_bytes_per_second.max(MIN_BYTES_PER_SECOND)),
    }
}

/// Room an archive needs on its volume before the original is removed: a
/// third of the original's size (zstd -3 does 4-5x on transcripts) plus a
/// fixed margin, so archiving never fills the disk to make space.
pub(crate) const SPACE_MARGIN_BYTES: u64 = 256 * 1024 * 1024;

/// Whether `bytes` of transcript may be archived with `available` bytes
/// free on the archive volume.
pub(crate) fn fits(available: u64, bytes: u64) -> bool {
    available >= (bytes / 3).saturating_add(SPACE_MARGIN_BYTES)
}

/// Sleeps as needed so the bytes it is told about never run ahead of the rate.
#[derive(Debug)]
pub(crate) struct Pacer {
    rate: Option<u64>,
    window_started: Instant,
    window_bytes: u64,
    slept: Duration,
}

impl Pacer {
    /// Total time spent sleeping.
    pub fn slept(&self) -> Duration {
        self.slept
    }
}
