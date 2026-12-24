//! What the kernel says about a process id.

use super::*;

/// Whether `pid` is a live, non-zombie process, answered by the kernel without
/// forking. `None` means the kernel did not say, and the caller falls back to
/// `ps`.
///
/// On Linux the state is the field after the parenthesised comm in
/// `/proc/<pid>/stat`. The comm may itself contain spaces and parentheses, so
/// the state is taken from the *last* `)` rather than by splitting the whole
/// line on whitespace. A missing entry is left to `ps` rather than read as
/// dead, so a procfs mounted with restricted visibility cannot make a live
/// agent look gone.
#[cfg(target_os = "linux")]
pub(in super::super) fn kernel_pid_alive(pid: i64) -> Option<bool> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let state = stat.rsplit_once(')')?.1.trim_start().chars().next()?;
    // A zombie still has a `/proc` entry; `kill -0` would report it alive.
    Some(state != 'Z' && state != 'X')
}

/// On macOS, `proc_pidinfo(PROC_PIDTBSDINFO)` is the same data `ps` reads,
/// without the fork. `ESRCH` is a definite "no such process", and is also what
/// the kernel returns for an exited-but-unreaped child (a zombie that `ps`
/// still lists with state `Z`), so zombies read as dead here. Any other
/// failure (`EPERM` for another user's process) is left to `ps`. The `SZOMB`
/// check covers a bsdinfo record that does describe a zombie.
#[cfg(target_os = "macos")]
pub(in super::super) fn kernel_pid_alive(pid: i64) -> Option<bool> {
    // From <sys/proc.h>: a process that has exited but not been reaped.
    const SZOMB: u32 = 5;
    let pid = i32::try_from(pid).ok()?;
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
        let gone =
            written <= 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        return gone.then_some(false);
    }
    // SAFETY: the buffer was zero-initialized and then fully written, and
    // proc_bsdinfo is plain integers and byte arrays, valid for any bits.
    let info = unsafe { info.assume_init() };
    Some(info.pbi_status != SZOMB)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(in super::super) fn kernel_pid_alive(_pid: i64) -> Option<bool> {
    None
}
