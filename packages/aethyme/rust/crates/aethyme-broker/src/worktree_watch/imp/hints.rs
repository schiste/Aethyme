//! Hint files, the clock and worktree keys.

use super::*;

/// Drop the result of writing or removing one of this module's files.
///
/// Every file here is a hint, never broker state: a missing or stale
/// request, counter or answer makes the next command ask Git, and a
/// counter that could not be published stays marked and is retried.
pub(super) fn hint<T, E>(_result: Result<T, E>) {}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// A stable file name for a canonical worktree path.
pub(crate) fn key_for(canonical: &Path) -> String {
    let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
    digest[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
