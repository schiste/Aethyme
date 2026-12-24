//! Admitting a gate when CPUs are idle.

use super::*;

/// Environment variable through which every gate command learns how many
/// logical CPUs were idle as it started. Gates choose their own worker counts
/// from it; the broker only reports the measurement. It is removed, not left
/// inherited, when the load cannot be read, so a command never sizes itself
/// on a number the broker did not measure.
pub(crate) const IDLE_CPUS_ENV: &str = "AETHYME_GATE_IDLE_CPUS";

/// Logical CPUs not covered by the one-minute load at gate start: the CPU
/// count minus the load, rounded down and never negative. `None` when either
/// reading is missing or invalid, so callers can tell "no capacity" from
/// "not measured".
pub(crate) fn idle_cpus(load_1m: Option<f64>, cpu_count: Option<i64>) -> Option<u64> {
    let (load_1m, cpu_count) = (load_1m?, cpu_count?);
    if !load_1m.is_finite() || load_1m < 0.0 || cpu_count <= 0 {
        return None;
    }
    Some((cpu_count as f64 - load_1m).max(0.0).floor() as u64)
}

/// Resolve load admission for one configured gate using an injected host.
/// Production supplies the system host; tests use deterministic samples.
pub(crate) fn admit_gate_with(
    gate: &Gate,
    progress: &dyn GateProgressSink,
    host: &dyn AdmissionHost,
) -> Admission {
    admit(
        &gate.name,
        effective_max_load_per_cpu(gate.cost, gate.max_load_per_cpu),
        load_wait_bound(gate),
        host,
        progress,
    )
}
