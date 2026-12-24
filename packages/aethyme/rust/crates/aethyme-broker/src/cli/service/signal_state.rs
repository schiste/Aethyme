//! Restoring and building signal state.

use super::*;

#[cfg(unix)]
pub(super) fn restore_service_signal_mask(mask: &libc::sigset_t) -> std::io::Result<()> {
    // SAFETY: `mask` is the live signal set captured by `pthread_sigmask` in
    // `ServiceSignals::install`; a null old-set pointer is allowed here.
    let result = unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, mask, std::ptr::null_mut()) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(result))
    }
}

#[cfg(unix)]
pub(super) fn restore_service_signal_handler(
    signal: libc::c_int,
    handler: &libc::sigaction,
) -> std::io::Result<()> {
    // SAFETY: `handler` is a saved disposition returned by `sigaction` and the
    // null old-action pointer is allowed when restoring it.
    let result = unsafe { libc::sigaction(signal, handler, std::ptr::null_mut()) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(unix)]
pub(super) fn set_service_signal_set(
    set: &mut libc::sigset_t,
    signals: &[libc::c_int],
) -> std::io::Result<()> {
    // SAFETY: `set` is a live, aligned `sigset_t`; the function only fills it.
    if unsafe { libc::sigemptyset(set) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    for signal in signals {
        // SAFETY: `set` is live and each signal is one of SIGINT/SIGTERM.
        if unsafe { libc::sigaddset(set, *signal) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}
