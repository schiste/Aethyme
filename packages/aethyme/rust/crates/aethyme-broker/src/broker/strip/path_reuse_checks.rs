//! Whether a later session took over a checkout path.

use super::*;

/// When the checkout folder was created (epoch ms): the directory's birth
/// time where the filesystem records one, otherwise the status-change time
/// of its `.git` file (written once when Git creates the worktree; the
/// directory's own change time moves whenever an entry is added).
pub(crate) fn checkout_created_ms(worktree: &Path) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    let to_ms = |time: std::time::SystemTime| {
        time.duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|since| i64::try_from(since.as_millis()).ok())
    };
    if let Some(born) = std::fs::symlink_metadata(worktree)
        .ok()
        .and_then(|metadata| metadata.created().ok())
        .and_then(to_ms)
    {
        return Some(born);
    }
    let dot_git = std::fs::symlink_metadata(worktree.join(".git")).ok()?;
    dot_git
        .ctime()
        .checked_mul(1_000)
        .map(|ms| ms + dot_git.ctime_nsec() / 1_000_000)
}

/// Whether `session` is not the row that judges the folder at its path,
/// given every row recorded for that path (`rows`, `session` among them):
///
/// - a session recorded as cleaned judges a leftover folder only when every
///   row at the path is cleaned too; any closed or open row there owns the
///   folder (it may hold that session's work), so the cleaned one is
///   superseded and that row's own judgement decides;
/// - a closed session is superseded only by a newer row that is not
///   cleaned: the newest closed row judges, and a cleaned row never takes a
///   folder from a closed one.
///
/// So every folder whose rows are all closed or cleaned has exactly one
/// judge that is never superseded, and a path reused by many cleaned rows
/// (paths derived from task text are) is retired through any of them.
pub(crate) fn path_superseded_by(session: &Session, rows: &[Session]) -> bool {
    superseder_of(session, rows).is_some()
}

/// The row that supersedes `session` at its path under
/// [`path_superseded_by`] (the newest such), if any.
pub(crate) fn superseder_of(session: &Session, rows: &[Session]) -> Option<i64> {
    rows.iter()
        .filter(|row| row.cleanup_state != crate::SessionCleanupState::Cleaned)
        .filter(|row| {
            session.cleanup_state == crate::SessionCleanupState::Cleaned || row.id > session.id
        })
        .map(|row| row.id)
        .max()
}

/// The row that judges a folder, of the closed or cleaned rows recorded
/// for its path: the newest closed one, else the newest (all are cleaned).
/// The one row [`path_superseded_by`] never supersedes.
pub(super) fn judges_before(row: &Session, current: &Session) -> bool {
    let rank = |session: &Session| {
        (
            session.cleanup_state != crate::SessionCleanupState::Cleaned,
            session.id,
        )
    };
    rank(row) > rank(current)
}
