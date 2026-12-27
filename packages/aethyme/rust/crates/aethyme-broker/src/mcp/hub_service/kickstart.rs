use super::*;

/// Start the launchd agent's hub: `launchctl kickstart`, which refuses when
/// the job is not bootstrapped. Whether the hub then answers is up to the
/// caller's wait.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn kickstart_with(plan: &Plan, run: Runner<'_>) -> bool {
    let _span = crate::phase_telemetry::span("mcp_hub_service_kickstart");
    matches!(
        run(&["kickstart".to_string(), target(plan)]),
        Ok(Observation::Success)
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn start(directory: &Path) -> bool {
    current_plan(directory)
        .map(|plan| kickstart_with(&plan, &crate::scheduled_service::launchd::launchctl))
        .unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn start(_directory: &Path) -> bool {
    false
}
