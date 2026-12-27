//! Who owns a temporary file.

use super::*;

pub(super) enum Shared {
    FromPool,
    IntoPool,
    LeftAlone,
}

/// The process id in a temporary's name, `.aethyme-share-<pid>-<n>.tmp`
/// exactly, or `None` for any other name.
pub(super) fn temporary_owner(name: &str) -> Option<u32> {
    let rest = name.strip_prefix(".aethyme-share-")?.strip_suffix(".tmp")?;
    let (pid, counter) = rest.split_once('-')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(pid) || !digits(counter) {
        return None;
    }
    pid.parse().ok()
}

/// Whether a process with this id exists. Unknown means alive, so a
/// temporary is only removed when its owner is certainly gone.
#[cfg(unix)]
pub(super) fn process_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return true;
    };
    // SAFETY: signal 0 only checks that the process exists and may be
    // signalled; nothing is delivered.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(not(unix))]
pub(super) fn process_alive(_pid: u32) -> bool {
    true
}
