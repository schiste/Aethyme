//! The heartbeat file of a long command.

use super::*;

/// Remove a heartbeat file or its temporary. Best effort: a file left behind
/// is what a `SIGKILL` leaves too, and readers check its `pid` and age.
pub(super) fn remove_quietly(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Remove the heartbeat file of the command being interrupted.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn remove_heartbeat(deadline: Instant) {
    if let Some(running) = lock_within(&RUNNING, deadline)
        && let Some(path) = running
            .as_ref()
            .and_then(|running| running.heartbeat.clone())
    {
        remove_quietly(&path);
    }
}

/// Refresh the running command's heartbeat file. Only in a checkout that
/// already has `.aethyme/`: a heartbeat never creates repository state.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn write_heartbeat() {
    let deadline = Instant::now() + Duration::from_secs(1);
    let Some(main_root) = main_root_for(deadline) else {
        return;
    };
    if !main_root.join(".aethyme").is_dir() {
        return;
    }
    // Held while writing, so a command that ends meanwhile removes the file
    // after it is written, never before.
    let Some(mut running) = lock_within(&RUNNING, deadline) else {
        return;
    };
    let Some(running) = running.as_mut() else {
        return;
    };
    let Some(label) = super::super::telemetry::safe_command_surface(&running.args) else {
        return;
    };
    let now = Instant::now();
    let open = running.recorder.open_spans(now);
    let updated_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    let session = match SESSION.load(Ordering::Relaxed) {
        NO_SESSION => session_flag(&running.args),
        id => Some(id),
    };
    let record = serde_json::json!({
        "schema_version": 1,
        "pid": std::process::id(),
        "aethyme_version": env!("CARGO_PKG_VERSION"),
        "command": label,
        "session_id": session,
        "started_at_ms": running.started_unix_ms,
        "updated_at_ms": updated_at_ms,
        "elapsed_ms": (now - running.started).as_millis() as u64,
        "in_span": open.last().map(|span| span.name),
        "open_spans": open_spans_json(&open),
        "open_span_elapsed_ms": open_elapsed_json(&open),
    });
    let directory = main_root.join(HEARTBEAT_DIR);
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    let path = directory.join(format!("{}.json", std::process::id()));
    let temporary = directory.join(format!(".{}.json.tmp", std::process::id()));
    let Ok(bytes) = serde_json::to_vec(&record) else {
        return;
    };
    if std::fs::write(&temporary, bytes).is_ok() && std::fs::rename(&temporary, &path).is_ok() {
        running.heartbeat = Some(path);
    } else {
        remove_quietly(&temporary);
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn heartbeat_interval() -> Duration {
    std::env::var(HEARTBEAT_INTERVAL_ENV)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map_or(HEARTBEAT_INTERVAL, |millis| {
            Duration::from_millis(millis.max(50))
        })
}
