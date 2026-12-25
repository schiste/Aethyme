//! Names and consequences of an interrupted measurement.

use super::*;

impl MeasurementInterruptionReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MemoryPressure => "memory_pressure",
            Self::Deadline => "deadline",
            Self::RootChanged => "root_changed",
            Self::RotationPending => "rotation_pending",
            Self::RootUnavailable => "root_unavailable",
            Self::ScanRefused => "scan_refused",
        }
    }

    pub(super) fn counter(self) -> &'static str {
        match self {
            Self::MemoryPressure => "preparation_cache_measurement_interrupted_memory_pressure",
            Self::Deadline => "preparation_cache_measurement_interrupted_deadline",
            Self::RootChanged => "preparation_cache_measurement_interrupted_root_changed",
            Self::RotationPending => "preparation_cache_measurement_interrupted_rotation_pending",
            Self::RootUnavailable => "preparation_cache_measurement_interrupted_root_unavailable",
            Self::ScanRefused => "preparation_cache_measurement_interrupted_scan_refused",
        }
    }

    /// A changed root makes the request obsolete: the store it named is
    /// gone, and the next inconclusive check queues the current one.
    pub(super) fn drops_request(self) -> bool {
        matches!(self, Self::RootChanged)
    }

    /// Failures that repeat for the same store until it changes: back off
    /// exponentially instead of re-walking it every ten minutes.
    pub(super) fn backs_off(self) -> bool {
        matches!(self, Self::Deadline | Self::ScanRefused)
    }
}
