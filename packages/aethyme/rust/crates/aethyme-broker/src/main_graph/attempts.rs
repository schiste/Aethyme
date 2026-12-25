//! Recording build attempts and what produced them.

use super::*;

/// Record an attempt as a failure before extraction starts. A build that
/// aborts the process (stack overflow, kill) never reaches the bookkeeping
/// after it, and without this the next tick would start the same build again.
/// A finished build overwrites the record. Returns what was written.
pub(super) fn record_attempt(root: &Path, state: &MainGraphState) -> MainGraphState {
    let mut pending = state.clone();
    pending.failures = pending.failures.saturating_add(1);
    let shift = pending.failures.saturating_sub(1).min(10);
    let backoff = BASE_BACKOFF.saturating_mul(1 << shift).min(MAX_BACKOFF);
    pending.next_attempt_ms = state.last_attempt_ms.saturating_add(ms_i64(backoff));
    pending.last_error = Some("the previous build attempt did not finish".into());
    save_state(root, &pending);
    pending
}

/// The indexer reports its phase times; they are replayed as spans here
/// because the extraction runs on worker threads, which carry no recorder.
pub(super) fn record_build_phases(stats: &BuildStats) {
    phase_telemetry::add("main_graph_build_read", stats.read);
    phase_telemetry::add("main_graph_build_extract", stats.extract);
    phase_telemetry::add("main_graph_build_resolve", stats.resolve);
    phase_telemetry::add("import_map_rust", stats.rust);
    phase_telemetry::add("import_map_php", stats.php);
}

pub(super) fn engine_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
