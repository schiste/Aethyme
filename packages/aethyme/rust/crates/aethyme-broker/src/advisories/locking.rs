//! The projection lock, and quoting.

use super::*;

/// Serialize concurrent projectors; blocks until the lock is free.
pub(super) fn acquire_projection_lock(main_root: &Path) -> io::Result<ExclusiveFileLock> {
    let run_dir = main_root.join(".aethyme/run");
    std::fs::create_dir_all(&run_dir)?;
    ExclusiveFileLock::acquire(open_lock_file(&run_dir.join("broker-advisory.lock"))?)
}

pub(super) fn quoted(value: &str) -> String {
    serde_json::to_string(value).expect("serializing a string cannot fail")
}
