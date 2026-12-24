//! Stopping the shared hubs a test started.

/// Stop the shared hubs a test's `aethyme mcp connect` calls started under
/// its own host state directory (`<state>/mcp/hub/*.pid`), so none outlives
/// the test, a failed assertion included. A pid is signalled only while its
/// command line names that state directory, so a stale pid file never hits
/// another process.
#[cfg(unix)]
pub fn stop_hubs(state: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(state.join("mcp/hub")) else {
        return;
    };
    let state = state.display().to_string();
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.extension().is_none_or(|extension| extension != "pid") {
            continue;
        }
        let Some(pid) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| text.trim().parse::<i32>().ok())
            .filter(|pid| *pid > 1)
        else {
            continue;
        };
        let owned = std::process::Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains(&state));
        if owned {
            // SAFETY: SIGTERM to the hub this test started, checked above.
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }
}
