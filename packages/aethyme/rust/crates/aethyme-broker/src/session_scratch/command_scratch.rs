//! The scratch directory handed to a session's commands.

use super::*;

/// Allocated bytes under `path` (never following a link or crossing a
/// device), walking until `deadline`; `false` when it stopped short.
pub(crate) fn measure(path: &Path, deadline: Instant) -> (u64, bool) {
    let Some(device) = crate::storage_ledger::device_of(path) else {
        return (0, true);
    };
    let mut pending = vec![path.to_path_buf()];
    let mut usage = crate::storage_ledger::Usage::default();
    let complete = crate::storage_ledger::walk_until(
        &mut pending,
        &mut usage,
        device,
        deadline,
        crate::storage_ledger::BEAT_EVERY,
        &mut || {},
    );
    (usage.bytes, complete)
}

/// Scratch directories resolved in this process, by session, for commands
/// the broker spawns where only the session id is at hand (gate commands).
/// Process-wide on purpose: gate workers run on other threads.
static RESOLVED_FOR_COMMANDS: Mutex<BTreeMap<i64, PathBuf>> = Mutex::new(BTreeMap::new());

/// Remember `path` as `session_id`'s scratch directory for commands this
/// process spawns.
pub(crate) fn remember_for_commands(session_id: i64, path: &Path) {
    RESOLVED_FOR_COMMANDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id, path.to_path_buf());
}

/// The scratch directory remembered for `session_id`, when it still exists.
pub(crate) fn remembered_for_commands(session_id: i64) -> Option<PathBuf> {
    RESOLVED_FOR_COMMANDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&session_id)
        .filter(|path| path.is_dir())
        .cloned()
}
