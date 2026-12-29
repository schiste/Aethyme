//! What the guard did: a bounded log and a desktop notification.

use std::io::Write as _;
use std::path::Path;

const LOG_LIMIT: u64 = 1024 * 1024;

/// Append one event to `memory-guard.jsonl`, starting over at 1 MiB. Program
/// names only: no arguments, paths or task text.
pub(super) fn record(
    directory: &Path,
    event: &str,
    available: u32,
    program: &str,
    footprint_mib: u64,
) {
    let path = directory.join("memory-guard.jsonl");
    let full = std::fs::metadata(&path).is_ok_and(|meta| meta.len() > LOG_LIMIT);
    let line = serde_json::json!({
        "ts_ms": super::thresholds::now_ms(),
        "event": event,
        "available_pct": available,
        "program": program,
        "footprint_mib": footprint_mib,
    });
    let written = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!full)
        .truncate(full)
        .open(path)
        .and_then(|mut file| writeln!(file, "{line}"));
    crate::warn_unrecorded("log what the memory guard did", written);
}

/// Tell the person at the Mac, without holding the watcher up.
pub(super) fn notify(programs: &[&str]) {
    let text = format!(
        "Memory is almost full. Aethyme paused {} and continues it when there is room. \
         See: aethyme broker advanced resources memory",
        programs.join(", ")
    );
    std::thread::spawn(move || {
        crate::host_janitor::toolgc::notify_titled("Work paused to protect this Mac", &text)
    });
}
