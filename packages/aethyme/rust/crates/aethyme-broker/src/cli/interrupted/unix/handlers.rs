//! The dispositions replaced while a command runs.

use super::*;

/// The dispositions replaced while a command runs, restored on drop.
pub(in super::super) struct Handlers {
    pub(super) replaced: Vec<(libc::c_int, libc::sigaction)>,
}

impl Handlers {
    pub(in super::super) fn install() -> Option<Self> {
        if !ensure_watcher() {
            return None;
        }
        let mut replaced = Vec::new();
        for signal in SIGNALS {
            // SAFETY: `sigaction` is plain data; zeroed is a valid output.
            let mut previous = unsafe { std::mem::zeroed::<libc::sigaction>() };
            // SAFETY: a null new action only reads the current one.
            if unsafe { libc::sigaction(signal, std::ptr::null(), &mut previous) } != 0 {
                continue;
            }
            // Ignored (`nohup`) or handled by someone else: leave it.
            if previous.sa_sigaction != libc::SIG_DFL {
                continue;
            }
            // SAFETY: as above.
            let mut action = unsafe { std::mem::zeroed::<libc::sigaction>() };
            action.sa_sigaction = on_signal as *const () as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            // SAFETY: `sa_mask` is a live field `sigemptyset` initialises.
            unsafe { libc::sigemptyset(&mut action.sa_mask) };
            // SAFETY: both structs are live for the call.
            if unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) } == 0 {
                replaced.push((signal, previous));
            }
        }
        Some(Self { replaced })
    }
}

impl Drop for Handlers {
    fn drop(&mut self) {
        for (signal, previous) in &self.replaced {
            // SAFETY: restores a disposition `sigaction` returned.
            unsafe { libc::sigaction(*signal, previous, std::ptr::null_mut()) };
        }
    }
}
