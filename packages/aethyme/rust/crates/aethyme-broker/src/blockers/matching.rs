//! Small tests of processes and remotes.

use super::*;

pub(super) fn short(tree: &str) -> &str {
    &tree[..12.min(tree.len())]
}

/// Whether `pid` names a process that still exists and has not exited.
/// `EPERM` means it exists under another user, which is still alive for every
/// purpose here. A zombie (exited, not yet reaped by a parent that is itself
/// stuck) answers `kill(pid, 0)` like a live process, yet it holds nothing and
/// will never act: it reads as dead, so a lifecycle lock record, ticket or
/// writer holder naming one is not waited behind.
pub(crate) fn process_alive(pid: i64) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    // SAFETY: `kill` with signal 0 checks existence and permission without
    // delivering a signal, taking the pid by value. It dereferences no pointer
    // this crate owns, so `pid` only has to be a valid i32.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return crate::broker::pid_alive(i64::from(pid));
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Whether a host-operation remote key names one of `keys` or a scope below it.
pub(super) fn remote_key_matches(keys: &[String], remote_key: &str) -> bool {
    keys.iter()
        .any(|key| remote_key == key || remote_key.starts_with(&format!("{key}::")))
}
