//! The memory pressure level.

use super::*;

/// What one memory pressure reading allows unattended deletion to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) enum MemoryPressureLevel {
    /// Delete at the rate limit.
    Normal,
    /// Throttle: a bounded wait, then proceed slowly.
    Warning,
    /// Hard stop: no deletion starts.
    Critical,
}

/// `kern.memorystatus_vm_pressure_level`: 1 normal, 2 warning, 4 critical.
/// Anything above warning is read as critical, and a value this table does
/// not know (zero, negative) as warning: an unexpected reading never runs
/// deletion at full speed, and never stops it without evidence of critical
/// pressure.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn memory_pressure_level(level: i32) -> MemoryPressureLevel {
    match level {
        1 => MemoryPressureLevel::Normal,
        level if level > 2 => MemoryPressureLevel::Critical,
        _ => MemoryPressureLevel::Warning,
    }
}

/// The sample fields of one macOS level read: `(memory_elevated,
/// memory_warning)`. A failed read is a warning, as conservative as an
/// unknown level: throttled, never full speed.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn memory_sample_from_level(level: Option<i32>) -> (Option<bool>, Option<bool>) {
    match level.map(memory_pressure_level) {
        None => (None, Some(true)),
        Some(level) => (
            Some(level == MemoryPressureLevel::Critical),
            Some(level == MemoryPressureLevel::Warning),
        ),
    }
}
