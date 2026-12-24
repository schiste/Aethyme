//! Process start times.

use super::*;

/// When `pid` started, as an opaque value comparable only on this host:
/// microseconds since the epoch on macOS, clock ticks since boot on Linux.
/// `None` when the process does not exist or the platform cannot say.
#[cfg(target_os = "macos")]
pub(crate) fn process_start_time(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a writable buffer of exactly `size` bytes, and
    // proc_pidinfo writes at most `size` bytes into it.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: the buffer was zero-initialized and then fully written, and
    // proc_bsdinfo is plain integers and byte arrays, valid for any bits.
    let info = unsafe { info.assume_init() };
    Some(
        info.pbi_start_tvsec
            .saturating_mul(1_000_000)
            .saturating_add(info.pbi_start_tvusec),
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn process_start_time(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    linux_stat_start_time(&stat)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn process_start_time(_pid: i32) -> Option<u64> {
    None
}

/// Field 22 (`starttime`) of a `/proc/<pid>/stat` line. The command name in
/// field 2 is parenthesized and may itself contain spaces and parentheses, so
/// fields are counted from the last `)`.
#[cfg(any(target_os = "linux", test))]
pub(super) fn linux_stat_start_time(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    // `rest` begins at field 3, so field 22 is the 20th entry.
    rest.split_whitespace().nth(19)?.parse().ok()
}
