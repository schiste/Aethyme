//! Whether jj is using the repository right now.

use super::*;

/// Whether a working copy's lock is held right now (one non-blocking try,
/// with JJ's protocol); a link or an unusable directory counts as busy.
pub(super) fn working_copy_busy(workspace: &Workspace) -> bool {
    let working_copy = Workspace::working_copy(&workspace.root);
    if !real_directory(&workspace.root.join(".jj")) || !real_directory(&working_copy) {
        return true;
    }
    with_working_copy_lock(
        &working_copy.join("working_copy.lock"),
        Duration::ZERO,
        || (),
    )
    .is_none()
}

/// When the newest JJ operation landed: the latest modification time of
/// the head files and of the operation files. `None` when unreadable.
pub(super) fn last_operation_at(repo: &Path) -> Option<SystemTime> {
    let mut newest = SystemTime::UNIX_EPOCH;
    for directory in [
        repo.join("op_heads").join("heads"),
        store(repo).join("operations"),
    ] {
        for entry in std::fs::read_dir(directory).ok()? {
            let entry = entry.ok()?;
            if !entry.file_name().to_str().is_some_and(is_id) {
                continue;
            }
            newest = newest.max(entry.metadata().ok()?.modified().ok()?);
        }
    }
    Some(newest)
}

/// Whether a `ps` listing (one command name per line, possibly a path)
/// names a `jj` process.
pub(crate) fn listing_names_jj(listing: &str) -> bool {
    listing.lines().any(|line| {
        let command = line.trim();
        Path::new(command)
            .file_name()
            .and_then(|name| name.to_str())
            == Some("jj")
    })
}

/// Whether any `jj` process runs on this host: `ps -A -o comm=` (no extra
/// permissions on macOS or Linux). Which repository a process works on is
/// not reliably visible, so any `jj` counts.
pub(crate) fn jj_process_running() -> Result<bool, String> {
    let _span = crate::phase_telemetry::span("jj_op_history_process_check");
    let mut command = std::process::Command::new(crate::system_programs::ps());
    command.args(["-A", "-o", "comm="]);
    let output = crate::bounded_output::output_within(&mut command, PROCESS_LIST_LIMIT)
        .map_err(|error| format!("could not list processes: {error}"))?
        .ok_or_else(|| "the process listing timed out".to_string())?;
    if !output.status.success() {
        return Err(format!("ps failed: {}", output.status));
    }
    Ok(listing_names_jj(&String::from_utf8_lossy(&output.stdout)))
}
