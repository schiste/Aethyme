//! The service's signal handling while it runs.

use super::*;

#[cfg(unix)]
pub(super) static SERVICE_STOP: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn stop_service_on_signal(_signal: libc::c_int) {
    // `AtomicBool` is lock-free. This handler only sets static process state;
    // it does not touch a stack pointer, allocate, or invoke non-signal-safe IO.
    SERVICE_STOP.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(unix)]
pub(super) struct ServiceSignals {
    pub(super) previous_int: libc::sigaction,
    pub(super) previous_term: libc::sigaction,
    pub(super) previous_mask: libc::sigset_t,
}

#[cfg(unix)]
impl ServiceSignals {
    pub(super) fn install() -> std::io::Result<Self> {
        use std::sync::atomic::Ordering;

        // This is the CLI process's only service instance. Install process-wide
        // handlers before pinning or binding; they cover any existing threads,
        // while newly spawned service threads inherit the unblocked mask.
        SERVICE_STOP.store(false, Ordering::Release);
        // SAFETY: `sigaction` is a plain C struct whose zeroed form is valid;
        // `sigemptyset` initializes its signal mask before installation.
        let mut action = unsafe { std::mem::zeroed::<libc::sigaction>() };
        // SAFETY: Zero is valid output storage; successful sigaction fills the prior disposition.
        let mut previous_int = unsafe { std::mem::zeroed::<libc::sigaction>() };
        // SAFETY: Zero is valid output storage; successful sigaction fills the prior disposition.
        let mut previous_term = unsafe { std::mem::zeroed::<libc::sigaction>() };
        // SAFETY: Zeroed sigset_t storage is initialized by sigemptyset before use.
        let mut watched = unsafe { std::mem::zeroed::<libc::sigset_t>() };
        set_service_signal_set(&mut action.sa_mask, &[])?;
        set_service_signal_set(&mut watched, &[libc::SIGINT, libc::SIGTERM])?;
        action.sa_sigaction = stop_service_on_signal as *const () as libc::sighandler_t;
        action.sa_flags = 0;
        // SAFETY: the action and output disposition are live, correctly aligned
        // `sigaction` structs for the duration of the call.
        if unsafe { libc::sigaction(libc::SIGINT, &action, &mut previous_int) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: as above; both structs remain live until `sigaction` returns.
        if unsafe { libc::sigaction(libc::SIGTERM, &action, &mut previous_term) } != 0 {
            let error = std::io::Error::last_os_error();
            crate::warn_unrecorded(
                "restore SIGINT handler after SIGTERM install failure",
                restore_service_signal_handler(libc::SIGINT, &previous_int),
            );
            return Err(error);
        }
        // Make the main thread eligible to receive process-directed signals;
        // newly created service threads inherit this unblocked mask. Other
        // pre-existing threads keep their own masks and use the same handler.
        // SAFETY: both signal sets are live and aligned; `previous_mask` is a
        // writable output for the prior mask of the current thread.
        let mut previous_mask = unsafe { std::mem::zeroed::<libc::sigset_t>() };
        // SAFETY: watched is initialized and previous_mask is writable, aligned output storage.
        let result =
            unsafe { libc::pthread_sigmask(libc::SIG_UNBLOCK, &watched, &mut previous_mask) };
        if result != 0 {
            let error = std::io::Error::from_raw_os_error(result);
            crate::warn_unrecorded(
                "restore SIGTERM handler after signal unblocking failure",
                restore_service_signal_handler(libc::SIGTERM, &previous_term),
            );
            crate::warn_unrecorded(
                "restore SIGINT handler after signal unblocking failure",
                restore_service_signal_handler(libc::SIGINT, &previous_int),
            );
            return Err(error);
        }
        Ok(Self {
            previous_int,
            previous_term,
            previous_mask,
        })
    }
}

#[cfg(unix)]
impl Drop for ServiceSignals {
    fn drop(&mut self) {
        crate::warn_unrecorded(
            "restore service signal mask",
            restore_service_signal_mask(&self.previous_mask),
        );
        crate::warn_unrecorded(
            "restore SIGTERM handler",
            restore_service_signal_handler(libc::SIGTERM, &self.previous_term),
        );
        crate::warn_unrecorded(
            "restore SIGINT handler",
            restore_service_signal_handler(libc::SIGINT, &self.previous_int),
        );
    }
}
