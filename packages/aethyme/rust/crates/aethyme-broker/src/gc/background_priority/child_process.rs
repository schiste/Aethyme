//! The priority of the children a worker spawns.

use super::*;

/// In a child process between `fork` and `exec` (a Git child of a
/// throttled worker): leave the macOS background band and set the child's
/// process-scope disk policy to `IOPOL_IMPORTANT`, an ordinary process's.
/// Two integer-only system calls on the child itself, safe after `fork`;
/// failures leave the inherited policy. Nothing elsewhere.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn raise_child_before_exec() {
    platform::raise_child_before_exec();
}

/// Whether a child Git process of this one should run at an ordinary disk
/// priority: only a read on behalf of a throttled process (macOS
/// `throttle`), never a Git deletion (`keeps_inherited`).
pub(crate) fn git_child_wants_ordinary_io(io_policy: &str, keeps_inherited: bool) -> bool {
    io_policy == "throttle" && !keeps_inherited
}
