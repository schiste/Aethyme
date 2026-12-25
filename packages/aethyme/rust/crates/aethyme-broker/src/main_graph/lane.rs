//! Requesting a detached builder lane.

use super::*;

fn lane_binary() -> Option<PathBuf> {
    let executable = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let built_for_tests = executable.components().any(|component| {
        matches!(component, std::path::Component::Normal(name) if name == "target" || name == "deps")
    });
    (!built_for_tests && executable.file_name()? == "aethyme").then_some(executable)
}

/// Start a detached builder lane when the map is behind the tracking ref.
/// Cheap and never blocks on the build: the caller (the PR-watch tick) keeps
/// its own budget.
pub fn request_build(main_root: &Path) -> RequestOutcome {
    let _span = phase_telemetry::span("main_graph_request");
    if crate::host_state::path_is_ephemeral(main_root) {
        return RequestOutcome::Unavailable;
    }
    let Ok(locator) = locate(main_root) else {
        return RequestOutcome::Unavailable;
    };
    let now = crate::clock::epoch_ms();
    let decision = plan(&locator, now, false);
    if decision != Decision::Build {
        return RequestOutcome::NotDue(decision);
    }
    let mut state = load_state(&locator.root);
    if now.saturating_sub(state.requested_at_ms) < ms_i64(REQUEST_SPACING) {
        return RequestOutcome::AlreadyRequested;
    }
    let Some(binary) = lane_binary() else {
        phase_telemetry::add("main_graph_request_runtime_unverified", Duration::ZERO);
        return RequestOutcome::Unavailable;
    };
    let mut command = Command::new(binary);
    command
        .args(["broker", "advanced", "main-graph", "build"])
        .current_dir(&locator.main_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    state.requested_at_ms = now;
    save_state(&locator.root, &state);
    match crate::bounded_output::spawn_serialized(&mut command) {
        Ok(_child) => {
            phase_telemetry::add("main_graph_request_spawned", Duration::ZERO);
            RequestOutcome::Spawned
        }
        Err(_) => {
            phase_telemetry::add("main_graph_request_spawn_failed", Duration::ZERO);
            RequestOutcome::Unavailable
        }
    }
}
