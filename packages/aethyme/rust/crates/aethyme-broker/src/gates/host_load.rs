//! Load and CPU of the host.

use super::*;

/// One-minute load average, or `None` when the platform will not report it.
/// A missing reading is recorded as unknown; it never fails the gate.
pub(crate) fn load_average_1m() -> Option<f64> {
    let mut loads = [0f64; 1];
    // SAFETY: `loads` is a valid, writable buffer of exactly the one element
    // requested, and `getloadavg` writes at most that many samples.
    let read = unsafe { libc::getloadavg(loads.as_mut_ptr(), 1) };
    (read >= 1 && loads[0].is_finite() && loads[0] >= 0.0).then_some(loads[0])
}

/// Logical CPUs online, so a load average can be normalised.
pub(crate) fn logical_cpu_count() -> Option<i64> {
    // SAFETY: `sysconf` takes a plain integer name and has no memory-safety
    // preconditions.
    let count = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    (count > 0).then_some(count as i64)
}

pub(super) fn cpu_suffix(environment: &GateEnvironment) -> String {
    environment
        .cpu_count
        .map(|cpus| format!("/{cpus} cpus"))
        .unwrap_or_default()
}
