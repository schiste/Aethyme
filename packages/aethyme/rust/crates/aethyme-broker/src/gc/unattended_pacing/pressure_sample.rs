//! One reading of memory, load and I/O pressure.

use super::*;

/// One reading of the system signals. `None` means the signal is unavailable
/// on this platform or could not be read; the pacer then proceeds at the rate
/// limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PressureSample {
    /// Memory pressure at the hard-stop level: macOS critical (level 4) or
    /// less than `memory_guard::STOP_BELOW_PCT` of memory available,
    /// Linux memory PSI at `PSI_MEMORY_SOME_AVG10_LIMIT`.
    pub(crate) memory_elevated: Option<bool>,
    /// Memory pressure at the throttle level: macOS warning (level 2), or a
    /// macOS level that could not be read or is unknown, which is never
    /// taken as normal. Linux has no separate warning level here.
    pub(crate) memory_warning: Option<bool>,
    pub(crate) load_elevated: Option<bool>,
}

/// Source of pressure samples; tests inject a scripted one.
pub(crate) trait PressureSignal {
    fn sample(&mut self) -> PressureSample;
}

/// Reads the platform's cheap pressure signals: on macOS
/// `kern.memorystatus_vm_pressure_level` and the one-minute load average, on
/// Linux `/proc/pressure/{memory,io}` and `/proc/loadavg`.
pub(crate) struct SystemPressure {
    pub(super) cores: usize,
}

impl SystemPressure {
    pub(crate) fn new() -> Self {
        Self {
            cores: std::thread::available_parallelism().map_or(1, |cores| cores.get()),
        }
    }
}

impl PressureSignal for SystemPressure {
    fn sample(&mut self) -> PressureSample {
        platform::sample(self.cores)
    }
}
