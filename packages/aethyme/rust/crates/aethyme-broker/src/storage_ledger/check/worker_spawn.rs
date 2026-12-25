//! Starting the worker process at low priority.

use super::*;

/// Whether `candidate --version` reports exactly this build.
fn reports_this_build(candidate: &Path) -> bool {
    let build = crate::version::current_binary_build();
    let output = std::process::Command::new(candidate)
        .arg("--version")
        .env(ENABLE_ENV, "0")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let Ok(output) = output else {
        return false;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    output.status.success()
        && text.split_whitespace().nth(1) == Some(build.version.as_str())
        && build
            .commit
            .as_deref()
            .is_none_or(|commit| text.contains(commit))
}

/// Start `aethyme storage worker` detached, in its own process group, from
/// the installed binary ([`worker_executable`]); nothing when only a test
/// harness, another binary linking the broker, or a temporary copy runs.
pub fn spawn_worker() -> io::Result<()> {
    let current = std::env::current_exe()?;
    if current.file_name().and_then(|name| name.to_str()) != Some("aethyme") {
        return Ok(());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let Some(executable) = worker_executable(
        &current,
        &install_locations(home.as_deref()),
        &reports_this_build,
    ) else {
        // Counted: the summary records the start that did not happen.
        if let Some(host_state) = crate::host_state::default_host_state_dir() {
            let mut summary = Summary::load(&host_state);
            summary.worker_spawns_skipped += 1;
            crate::warn_unrecorded("count a skipped worker start", summary.save(&host_state));
        }
        return Ok(());
    };
    let mut command = std::process::Command::new(executable);
    command
        .args(["storage", "worker"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let child = command.spawn()?;
    // Not waited for: it outlives this command.
    std::mem::forget(child);
    Ok(())
}

/// Lower this process's CPU and I/O priority (best effort).
pub fn lower_priority() {
    #[cfg(unix)]
    {
        // SAFETY: setpriority takes no pointers; it changes this process's
        // nice value.
        let _niced = unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
    }
    #[cfg(target_os = "linux")]
    {
        // ioprio_set(IOPRIO_WHO_PROCESS = 1, self, IOPRIO_CLASS_IDLE = 3 << 13).
        // SAFETY: a raw syscall with integer arguments only.
        let _idle = unsafe { libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13) };
    }
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn setiopolicy_np(
                iotype: libc::c_int,
                scope: libc::c_int,
                policy: libc::c_int,
            ) -> libc::c_int;
        }
        // IOPOL_TYPE_DISK = 0, IOPOL_SCOPE_PROCESS = 0, IOPOL_THROTTLE = 3
        // (<sys/resource.h>).
        // SAFETY: integer arguments only; it changes this process's policy.
        let _throttled = unsafe { setiopolicy_np(0, 0, 3) };
        // The background CPU band too: the worker used to inherit it from a
        // launchd-scheduled sweep, which now leaves that band before it
        // starts the worker (`gc::raise_scheduled_sweep_priority`).
        // SAFETY: setpriority takes no pointers; it changes this process's band.
        let _background =
            unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, libc::PRIO_DARWIN_BG) };
    }
}
