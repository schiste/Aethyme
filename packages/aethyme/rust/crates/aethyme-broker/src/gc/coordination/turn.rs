//! The right to run one repository's maintenance now.
use super::*;

thread_local! { static DISPATCHING: std::cell::Cell<bool> = const {std::cell::Cell::new(false)}; }

pub(in crate::gc) struct Turn {
    /// The queue locks; `None` when the queue could not be used.
    _held: Option<(queue::Ticket, ExclusiveFileLock)>,
}

impl Turn {
    pub(super) fn granted(ticket: queue::Ticket, dispatch: ExclusiveFileLock) -> Self {
        DISPATCHING.set(true);
        note("turn_granted");
        Self {
            _held: Some((ticket, dispatch)),
        }
    }

    /// A broken queue costs the ordering between repositories, never the
    /// maintenance: the host worker lock still admits one worker at a time.
    pub(super) fn without_queue(why: &'static str) -> Self {
        note(why);
        Self { _held: None }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        DISPATCHING.set(false);
    }
}

pub(super) fn dispatching() -> bool {
    DISPATCHING.get()
}
