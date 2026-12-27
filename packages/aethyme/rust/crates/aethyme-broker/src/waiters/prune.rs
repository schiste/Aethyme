//! Removing the records of waiters that are gone.

use super::*;

/// Remove the records of waiters whose process is gone. A waiter stopped by
/// a signal (Ctrl-C included) never runs `Drop`, so without this its record
/// would be listed by every later `status` until someone deleted it by hand.
/// Done by the next waiter rather than by `status`, which stays read-only.
pub(super) fn prune_gone(dir: &Path, alive: impl Fn(i64) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let Some(record) = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<WaitRecord>(&bytes).ok())
        else {
            continue;
        };
        if !alive(record.pid)
            && let Err(error) = std::fs::remove_file(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("Warning: cannot remove a gone waiter's record: {error}");
        }
    }
}
