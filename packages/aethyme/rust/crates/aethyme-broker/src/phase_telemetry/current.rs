//! The recorder installed on a thread.

use super::*;

/// Record this thread's spans into `recorder` until the guard drops.
pub(crate) fn install(recorder: Recorder) -> Installed {
    Installed(ACTIVE.with(|active| active.borrow_mut().replace(recorder)))
}

/// The recorder a thread about to hand work to other threads should pass on.
pub(crate) fn active() -> Option<Recorder> {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .map(|recorder| Recorder(recorder.0.clone(), recorder.parent_for_current_thread()))
    })
}
