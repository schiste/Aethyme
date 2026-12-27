//! Describing a refused host state access.

use super::*;

/// Explain a host-state I/O failure, naming the usual cause when access is denied.
///
/// Coordination state is host-scoped by design: it must be visible to every
/// worktree and clone, so it lives outside all of them. A sandbox that confines
/// writes to the invoking checkout therefore denies it, and the bare
/// `Operation not permitted` this surfaces reads as a broken installation. It
/// is not: the binary is fine and the path is usually owned correctly.
pub(crate) fn describe_host_state_io(path: &Path, source: &std::io::Error) -> String {
    let base = format!("{}: {source}", path.display());
    if !access_was_denied(source) {
        return base;
    }
    format!(
        "{base} — Aethyme coordination state is host-scoped and lives outside any single \
         worktree, so a sandbox or permission policy that confines writes to the checkout \
         denies it. This is not a missing or outdated installation. Either grant this \
         process access to that path, which keeps it coordinating with every other session \
         on the host, or point AETHYME_HOST_STATE_DIR at a writable location — which \
         succeeds but gives this process a private coordination domain: it will not see \
         leases, sessions or host resources held by anything else, so use it only where \
         isolation is what you want."
    )
}

/// EPERM and EACCES both mean "denied"; match the kind and the raw errno so a
/// platform that maps either differently still reports the useful message.
fn access_was_denied(source: &std::io::Error) -> bool {
    matches!(source.kind(), std::io::ErrorKind::PermissionDenied)
        || matches!(source.raw_os_error(), Some(1) | Some(13))
}

/// The same explanation for a SQLite open failure, which is how the denial
/// surfaces when it happens inside the database layer rather than a bare open.
pub(crate) fn describe_host_state_sqlite(error: &rusqlite::Error) -> String {
    let base = error.to_string();
    let cannot_open = matches!(
        error,
        rusqlite::Error::SqliteFailure(inner, _)
            if inner.code == rusqlite::ErrorCode::CannotOpen
                || inner.code == rusqlite::ErrorCode::PermissionDenied
    );
    if !cannot_open {
        return base;
    }
    format!(
        "{base} — the host-scoped coordination database could not be opened. A sandbox or \
         permission policy that confines writes to the invoking checkout denies it; this is \
         not a missing or outdated installation. For shared work, grant this process access \
         to the same host-state directory used by the other Aethyme sessions. Set \
         AETHYME_HOST_STATE_DIR to a writable directory only for intentionally isolated work; \
         it creates a private coordination domain and does not share host resource leases or \
         capacity with sessions using the shared directory."
    )
}
