//! Writing a pid file and cancelling obsolete runs.

use super::*;

/// Write a gate pidfile in one rename, so a reader never sees a torn record.
///
/// Not fsynced, unlike [`crate::atomic_file::with_synced_temporary`]: a
/// pidfile describes processes that do not survive a host crash, so
/// durability buys nothing, and a full sync on the gate start path delays the
/// moment a run becomes cancellable.
pub(super) fn write_gate_pidfile(path: &Path, record: &GatePidRecord) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("pidfile path has no parent: {}", path.display()),
        )
    })?;
    std::fs::create_dir_all(parent)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".gate-pid-")
        .tempfile_in(parent)?;
    temporary.write_all(record.render().as_bytes())?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Kill in-flight gate runs for `session_id` whose tree differs from
/// `current_tree` (issue #18): they test a superseded state. Records a
/// `cancelled` result for each. Returns the cancelled gate names.
///
/// A result that cannot be recorded is an error, not a silent skip: the run
/// was killed, and without the row nothing says why it has no outcome. The
/// pidfile is removed only after the row lands, so a retry retires it again.
pub fn cancel_obsolete_runs(
    store: &mut BrokerStore,
    main_root: &Path,
    session_id: i64,
    current_tree: &str,
) -> Result<Vec<String>, crate::BrokerError> {
    let dir = running_dir(main_root);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let prefix = format!("{session_id}-");
    let mut cancelled = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = file_name.strip_suffix(".pid") else {
            continue;
        };
        let Some(gate_name) = stem.strip_prefix(&prefix) else {
            continue;
        };
        let Ok(content) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Some(record) = GatePidRecord::parse(&content) else {
            continue;
        };
        let tree = record.tree.as_str();
        if tree == current_tree {
            continue;
        }
        // Kill the whole process group (the runner spawns each gate in
        // its own group for exactly this purpose). killpg directly:
        // the external `kill` utility on Linux parses "-<pgid>" as an
        // option and silently does nothing. Only a group whose leader is
        // provably the recorded process is signalled; a refusal means the
        // run is already gone (or unprovable), so it is still retired below.
        let live_start = process_start_time(record.pid.unwrap_or(record.pgid));
        if let Ok(pgid) = signal_target(&record, live_start) {
            // SAFETY: killpg takes plain integers and has no memory-safety
            // preconditions; signal_target proved the group is the gate's.
            unsafe {
                libc::killpg(pgid, libc::SIGTERM);
            }
        }
        store.record_gate_result(&NewGateResult {
            gate_name: gate_name.to_string(),
            tree_hash: tree.to_string(),
            definition_hash: String::new(),
            status: GateStatus::Cancelled,
            failure_class: None,
            exit_code: None,
            duration_ms: None,
            wait_duration_ms: None,
            first_output_ms: None,
            output_bytes: None,
            log_path: None,
            session_id: Some(session_id),
        })?;
        // The cancellation is recorded; a pidfile that survives is retired
        // again by the next pass (its process is gone, so nothing is signalled).
        let _ = std::fs::remove_file(entry.path());
        cancelled.push(gate_name.to_string());
    }
    Ok(cancelled)
}
