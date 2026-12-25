//! Recording the binding and unit template state.

use super::*;

/// Whether the record's plan parses and its unit came from an earlier
/// template (see [`UnitTemplate`]). The refresh verifies everything again
/// under its claim; this only decides whether to start one.
pub(super) fn record_unit_template_outdated(record: &InstallationRecord) -> bool {
    record
        .plan_bytes
        .as_deref()
        .and_then(|bytes| serde_json::from_slice::<Plan>(bytes).ok())
        .is_some_and(|plan| unit_template_outdated(&plan))
}

/// The binding of `record`'s recorded router, from its own fields: `gone`
/// when the router is recorded and missing, `unknown` when a field is
/// missing or the selector cannot be read. One `stat` and two
/// `canonicalize` calls at most; a `broker status` look computes it once.
pub(super) fn record_binding(record: &InstallationRecord) -> RuntimeBinding {
    match (record.router.as_deref(), record.managed_root.as_deref()) {
        (Some(router), Some(root)) => runtime_binding(router, root),
        (Some(router), None) if !router.exists() => RuntimeBinding::Gone,
        _ => RuntimeBinding::Unknown,
    }
}

/// Whether `running` is the router `managed_root` currently selects: the
/// only runtime a foreground command may rebind a service to by itself.
pub(super) fn running_is_current_selection(running: &Path, managed_root: &Path) -> bool {
    match (fs::canonicalize(running), current_selection(managed_root)) {
        (Ok(running), Some(current)) => running == current,
        _ => false,
    }
}

/// Whether the service's ticks are refusing: its last recorded tick error
/// is newer than its last finished pass (or there is no pass at all).
pub(super) fn tick_refusing(
    last_error_at_unix_ms: Option<u64>,
    last_pass_finished_unix_ms: Option<u64>,
) -> bool {
    match (last_error_at_unix_ms, last_pass_finished_unix_ms) {
        (Some(error), Some(pass)) => error > pass,
        (Some(_), None) => true,
        (None, _) => false,
    }
}
