//! The thread's outcome state and the reason code of a refusal.

use super::*;

thread_local! {
    pub(super) static METRIC_REPOSITORY: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
    pub(super) static METRIC_SESSION_ID: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
    pub(super) static WRAPPED_COMMAND_FAILURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static OUTCOME_REASON: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Record the stable reason code of this command's refusal or failure. The
/// first reason set wins: the typed error that stopped the command, not a
/// later wrapper of it.
pub(in super::super) fn set_outcome_reason(reason: impl Into<String>) {
    OUTCOME_REASON.with(|slot| {
        slot.borrow_mut().get_or_insert_with(|| reason.into());
    });
}

pub(in super::super) fn clear_outcome_reason() {
    OUTCOME_REASON.with(|slot| *slot.borrow_mut() = None);
}

pub(super) fn take_outcome_reason() -> Option<String> {
    OUTCOME_REASON.with(|slot| slot.borrow_mut().take())
}

/// Mark the current invocation's failure as the wrapped command's own exit,
/// not a broker failure. `exec` and `resources run` call this only when the
/// command ran, was not timed out, and the broker's own part succeeded.
pub(in super::super) fn mark_wrapped_command_failure(signalled: bool) {
    WRAPPED_COMMAND_FAILURE.with(|flag| flag.set(true));
    set_outcome_reason(if signalled {
        crate::scoreboard::WRAPPED_COMMAND_SIGNALLED
    } else {
        crate::scoreboard::WRAPPED_COMMAND_FAILED
    });
}
