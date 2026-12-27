//! Writing the row, then dying of the signal.

use super::*;

/// Park until the watcher re-raises the caught signal, which ends the
/// process. Should the watcher be gone, re-raise from here after its
/// budget and a margin, so the process still dies of the signal.
pub(in super::super) fn await_raise() -> ! {
    let until = Instant::now() + super::super::FLUSH_BUDGET + super::super::FLUSH_BUDGET;
    while Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    die_of(CAUGHT.load(Ordering::SeqCst))
}

/// Write the row (bounded), then die of `signal` as the default
/// disposition would have.
pub(super) fn interrupted(signal: libc::c_int) -> ! {
    let deadline = Instant::now() + super::super::FLUSH_BUDGET;
    let flush = std::thread::Builder::new()
        .name("aethyme-interrupt-flush".into())
        .spawn(move || {
            super::super::write_interrupted_row(signal, deadline);
            super::super::remove_heartbeat(deadline);
        });
    // Polled rather than joined: past the deadline the signal is raised
    // whether or not the row was written.
    if let Ok(flush) = flush {
        while !flush.is_finished() && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    die_of(signal)
}

/// Restore the default disposition of `signal` and raise it on this
/// thread, ending the process as the signal's default action does.
fn die_of(signal: libc::c_int) -> ! {
    // SAFETY: restoring the default disposition and unblocking `signal`
    // on this thread only; `raise` then delivers it here, and its default
    // action ends the process.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        let mut set = std::mem::zeroed::<libc::sigset_t>();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, signal);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
        libc::raise(signal);
    }
    // Unreachable unless the signal could not be delivered.
    // SAFETY: `_exit` ends the process without running anything else.
    unsafe { libc::_exit(128 + signal) }
}
