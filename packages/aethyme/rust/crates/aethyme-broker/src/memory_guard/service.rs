//! Starting the watcher from an agent's command, one per host.

use std::path::Path;
use std::time::Duration;

/// Hold the host's watcher lock; `None` while another watcher has it.
pub(super) fn take_lock(directory: &Path) -> Option<crate::file_lock::ExclusiveFileLock> {
    std::fs::create_dir_all(directory).ok()?;
    let file = crate::file_lock::open_lock_file(&directory.join("memory-guard.lock")).ok()?;
    crate::file_lock::ExclusiveFileLock::try_acquire(file).ok()?
}

/// Note that an agent runs commands, and start the watcher if none runs.
/// Only an installed `aethyme` on macOS does: a test or development binary
/// must not signal the host's processes.
pub(super) fn ensure_running() {
    if !cfg!(target_os = "macos") {
        return;
    }
    let canonical = |path: &Path| std::fs::canonicalize(path).ok();
    let Some(executable) = std::env::current_exe().ok() else {
        return;
    };
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let own = canonical(&executable);
    let installed = crate::storage_ledger::check::install_locations(home.as_deref())
        .iter()
        .any(|location| own.is_some() && canonical(location) == own);
    let Some(directory) = crate::host_state::default_host_state_dir().filter(|_| installed) else {
        return;
    };
    // The watcher ends when this note is old, so a failed write is reported.
    let noted = std::fs::create_dir_all(&directory)
        .and_then(|()| std::fs::write(directory.join("memory-guard.seen"), b""));
    crate::warn_unrecorded("note agent activity for the memory guard", noted);
    // The lock is free only while no watcher runs. Two hooks may both start
    // one; the second finds the lock taken and ends.
    if take_lock(&directory).is_none() {
        return;
    }
    let _span = crate::phase_telemetry::span("memory_guard_start");
    let mut command = std::process::Command::new(executable);
    command
        .args(["broker", "advanced", "resources", "__memory-guard"])
        .current_dir("/")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    if let Ok(child) = command.spawn() {
        // Not waited for: it outlives this hook.
        std::mem::forget(child);
    }
}

/// How long ago an agent last ran a command.
pub(super) fn idle_for(directory: &Path) -> Duration {
    std::fs::metadata(directory.join("memory-guard.seen"))
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|seen| seen.elapsed().ok())
        .unwrap_or_default()
}

/// This binary's file, so that a watcher ends after an update replaced it.
pub(super) fn binary_identity() -> Option<(std::time::SystemTime, u64)> {
    let meta = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}
