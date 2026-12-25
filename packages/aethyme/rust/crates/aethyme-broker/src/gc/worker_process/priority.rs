//! Processor and lane priority of a worker.

use super::*;

/// Lower the detached worker to background CPU and I/O priority. Called first
/// thing in the worker process, before any thread or child exists.
pub(crate) fn lower_artifact_worker_priority() -> BackgroundPriority {
    background_priority::lower_current_process()
}

/// Set the checkout retirement lane process to normal disk priority and
/// reduced CPU priority (macOS; see
/// `background_priority::raise_for_retirement_lane`).
pub(crate) fn raise_retirement_lane_priority() -> background_priority::DeleterPriority {
    background_priority::raise_for_retirement_lane()
}

/// Lift the scheduled GC service's `gc sweep` tick out of launchd's
/// background throttling (see `background_priority::raise_for_scheduled_sweep`)
/// and attach what took effect as `gc_sweep_service_priority`. Any other
/// command is left as it is.
pub(crate) fn raise_scheduled_sweep_priority(args: &[String]) {
    // The managed tick exists only on macOS; elsewhere its markers are refused.
    #[cfg(target_os = "macos")]
    let service_marker = crate::gc_sweep_service::managed_tick_requested();
    #[cfg(not(target_os = "macos"))]
    let service_marker = false;
    let Some(priority) = background_priority::raise_for_scheduled_sweep(args, service_marker)
    else {
        return;
    };
    crate::phase_telemetry::attach(
        "gc_sweep_service_priority",
        serde_json::json!({
            "io_policy": background_priority::current_io_policy(),
            "requested": priority.io_policy,
            "darwin_bg_cleared": priority.darwin_bg_cleared,
            "cpu_niced": priority.cpu_niced,
        }),
    );
}

/// See `background_priority::raise_child_before_exec`.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn raise_git_child_before_exec() {
    background_priority::raise_child_before_exec();
}
