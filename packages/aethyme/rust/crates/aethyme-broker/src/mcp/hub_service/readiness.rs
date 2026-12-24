use super::*;

/// Whether an installed unit starts this binary on `directory`, read from the
/// unit file alone (no `launchctl`). `connect` asks this on every attach, so
/// it must stay cheap; whether launchd has the job loaded is learned only
/// when nobody answers on the socket and `kickstart` is tried.
#[cfg(target_os = "macos")]
pub(crate) fn service_ready(directory: &Path) -> bool {
    let _span = crate::phase_telemetry::span("mcp_hub_service_ready");
    current_plan(directory)
        .and_then(|plan| unit_is_current(&plan))
        .unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn service_ready(_directory: &Path) -> bool {
    false
}
