//! Signal handling and exit descriptions.

#[cfg(unix)]
use super::SIGNALLED;
use std::io;

#[cfg(unix)]
extern "C" fn record_signal(signal: libc::c_int) {
    // Only a lock-free atomic store: async-signal-safe.
    SIGNALLED.store(signal, std::sync::atomic::Ordering::Relaxed);
}

/// Make SIGTERM, SIGINT and SIGHUP end the supervisor loop cleanly, so its
/// exit is recorded with the signal as the reason. Only the `env supervise`
/// process calls this; tests run the loop in-process without it.
#[cfg(unix)]
pub fn install_signal_handlers() -> io::Result<()> {
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: a zeroed sigaction is valid; its mask is emptied below and
        // the handler only stores to a static atomic.
        let mut action = unsafe { std::mem::zeroed::<libc::sigaction>() };
        // SAFETY: `sa_mask` is live storage that sigemptyset initialises.
        if unsafe { libc::sigemptyset(&mut action.sa_mask) } != 0 {
            return Err(io::Error::last_os_error());
        }
        action.sa_sigaction = record_signal as *const () as libc::sighandler_t;
        // SAFETY: `action` is a live, initialised sigaction for the call.
        if unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn install_signal_handlers() -> io::Result<()> {
    Ok(())
}
