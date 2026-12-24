//! Signals held back while the child is supervised.

use super::*;

#[cfg(unix)]
pub(super) struct BlockedSignals {
    pub(super) watched: libc::sigset_t,
    pub(super) previous: libc::sigset_t,
}

#[cfg(unix)]
impl BlockedSignals {
    pub(super) fn new() -> std::io::Result<Self> {
        // SAFETY: `libc::sigset_t` is a plain-old-data C struct of integers, so
        // every bit pattern is valid for it and `zeroed` is the empty set. Both
        // locals stay in scope and exclusively borrowed until the calls below
        // return.
        let mut watched = unsafe { std::mem::zeroed() };
        // SAFETY: as above — `sigset_t` is POD.
        let mut previous = unsafe { std::mem::zeroed() };
        // SAFETY: `watched` and `previous` are live, writable, correctly
        // aligned `sigset_t`s that outlive these calls. The `sig*` functions
        // take them by pointer and only read or fill the set, and
        // `pthread_sigmask` stores the previous mask through `previous` before
        // returning.
        unsafe {
            libc::sigemptyset(&mut watched);
            libc::sigaddset(&mut watched, libc::SIGINT);
            libc::sigaddset(&mut watched, libc::SIGTERM);
            libc::sigaddset(&mut watched, libc::SIGHUP);
            if libc::pthread_sigmask(libc::SIG_BLOCK, &watched, &mut previous) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(Self { watched, previous })
    }

    pub(super) fn pending(&self) -> Option<i32> {
        // SAFETY: `libc::sigset_t` is POD; `zeroed` is the empty set and
        // `pending` is a live, writable local.
        let mut pending = unsafe { std::mem::zeroed() };
        // SAFETY: `pending` is a live, writable, correctly aligned `sigset_t`
        // that outlives the call; `sigpending` only fills it.
        if unsafe { libc::sigpending(&mut pending) } != 0 {
            return None;
        }
        let has_watched = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP]
            .into_iter()
            // SAFETY: `pending` is a live, correctly aligned `sigset_t` and
            // `signal` is a valid `c_int` constant; `sigismember` only reads the
            // set and returns membership.
            .any(|signal| unsafe { libc::sigismember(&pending, signal) } == 1);
        if !has_watched {
            return None;
        }
        let mut signal = 0;
        // SAFETY: `self.watched` is a live `sigset_t` owned by `self`, and
        // `signal` is a live, writable `c_int` local. `sigwait` only reads the
        // set and writes the delivered signal number through `signal`.
        (unsafe { libc::sigwait(&self.watched, &mut signal) } == 0).then_some(signal)
    }
}

#[cfg(unix)]
impl Drop for BlockedSignals {
    fn drop(&mut self) {
        // SAFETY: `self.previous` is a live `sigset_t` recorded by `new`, and
        // the third argument is an explicit null out-pointer, which
        // `pthread_sigmask` documents as allowed when oldset is null. Restoring
        // the mask in `drop` touches only this thread's mask.
        unsafe {
            libc::pthread_sigmask(libc::SIG_SETMASK, &self.previous, std::ptr::null_mut());
        }
    }
}
