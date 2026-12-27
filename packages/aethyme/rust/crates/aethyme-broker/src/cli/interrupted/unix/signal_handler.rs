//! The async-signal-safe handler.

use super::*;

#[cfg(any(target_os = "linux", target_os = "android"))]
unsafe fn errno_location() -> *mut libc::c_int {
    // SAFETY: `__errno_location` returns this thread's errno slot.
    unsafe { libc::__errno_location() }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
unsafe fn errno_location() -> *mut libc::c_int {
    // SAFETY: `__error` returns this thread's errno slot.
    unsafe { libc::__error() }
}

/// Async-signal-safe: atomics, `write`, `signal` and `raise` only, and
/// errno is restored.
pub(super) extern "C" fn on_signal(signal: libc::c_int) {
    // SAFETY: the errno slot of the interrupted thread, valid for the
    // thread's lifetime; read and restored around `write`.
    let saved = unsafe { *errno_location() };
    if CAUGHT
        .compare_exchange(0, signal, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        // A second signal while the row is written: die now. The signal
        // is blocked while this handler runs, so it is delivered with the
        // default disposition as soon as the handler returns.
        // SAFETY: `signal` and `raise` are async-signal-safe and `signal`
        // is one of the caught signals.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    } else {
        let fd = PIPE_WRITE.load(Ordering::SeqCst);
        if fd >= 0 {
            let byte = signal as u8;
            // SAFETY: `write` is async-signal-safe; `byte` is a live local
            // and the descriptor is the pipe's non-blocking write end,
            // which is never closed.
            unsafe {
                libc::write(fd, (&raw const byte).cast(), 1);
            }
        }
    }
    // SAFETY: as above.
    unsafe { *errno_location() = saved };
}
