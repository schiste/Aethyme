//! Sampling host load and memory pressure.

use super::*;

/// Whether the host's one-minute load average exceeds its parallelism.
pub(crate) fn host_loaded() -> bool {
    let mut load = [0f64; 3];
    // SAFETY: `load` has room for the three samples requested.
    let samples = unsafe { libc::getloadavg(load.as_mut_ptr(), 3) };
    let parallelism = std::thread::available_parallelism().map_or(1, usize::from) as f64;
    samples >= 1 && load[0] > parallelism
}

/// One reading of the host's pressure: this deleter's load test plus the
/// unattended pacer's memory, load and Linux I/O signals.
pub(crate) fn sample_host_pressure() -> HostPressure {
    use crate::gc::unattended_pacing::PressureSignal;
    let sample = crate::gc::unattended_pacing::SystemPressure::new().sample();
    HostPressure {
        loaded: host_loaded() || sample.load_elevated == Some(true),
        memory_warning: sample.memory_warning == Some(true),
        memory_critical: sample.memory_elevated == Some(true),
    }
}
