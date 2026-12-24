//! The exit code and signal of a child.

use super::*;

pub(super) fn portable_exit_code(status: &std::process::ExitStatus) -> u8 {
    status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .unwrap_or_else(|| exit_signal(status).map_or(1, |signal| (128 + signal).min(255) as u8))
}

#[cfg(unix)]
pub(super) fn exit_signal(status: &std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt as _;
    status.signal()
}

#[cfg(not(unix))]
pub(super) fn exit_signal(_status: &std::process::ExitStatus) -> Option<i32> {
    None
}
