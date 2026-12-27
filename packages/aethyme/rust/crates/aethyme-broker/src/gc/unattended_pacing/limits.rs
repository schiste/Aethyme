//! Unlink rate, batch and pressure limits.

use super::*;

/// `[cleanup]` key in `.aethyme/config.toml`.
pub(crate) const UNLINK_RATE_CONFIG_KEY: &str = "unattended_unlinks_per_second";

/// Shipped unlink rate for unattended removal. A full-speed sweep on an
/// SSD runs one to two orders of magnitude faster; this still clears a
/// 300,000-entry dependency tree within one five-minute worker run.
pub(crate) const DEFAULT_UNATTENDED_UNLINKS_PER_SECOND: u32 = 1_000;

pub(super) const MAX_UNATTENDED_UNLINKS_PER_SECOND: i64 = 1_000_000;

/// Unlinks between two limiter and pressure checks: the "short sleep every N
/// entries". Small enough that a pause starts within a fraction of a second
/// at the default rate, large enough that the checks cost nothing measurable.
pub(crate) const PACING_BATCH_ENTRIES: u32 = 256;

/// How long one pressure pause sleeps before sampling again.
pub(super) const PRESSURE_POLL: Duration = Duration::from_secs(1);

/// Total time one worker run may spend paused for memory pressure before it
/// yields with its request retained. Load waits do not count against it.
pub(super) const MAX_PRESSURE_PAUSE_PER_RUN: Duration = Duration::from_secs(120);

/// How long each pacing batch waits while load stays elevated before it
/// proceeds anyway: the throttle. At the default rate a 256-entry batch
/// takes 256 ms, so sustained load cuts tree removal to about a fifth of
/// the configured rate (about 200 entries a second), never to zero.
pub(crate) const LOAD_BATCH_WAIT: Duration = PRESSURE_POLL;

/// How long the check before an unattended removal starts waits for
/// elevated load to clear before the removal proceeds throttled.
pub(crate) const LOAD_GATE_WAIT: Duration = Duration::from_secs(5);

/// One-minute load average per core above which the machine is "far above"
/// its capacity. Only a throttle signal: load never stops removal.
pub(super) const LOAD_PER_CORE_LIMIT: f64 = 2.0;

/// Linux PSI thresholds (percent of the last ten seconds some task stalled).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) const PSI_MEMORY_SOME_AVG10_LIMIT: f64 = 10.0;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) const PSI_IO_SOME_AVG10_LIMIT: f64 = 40.0;
