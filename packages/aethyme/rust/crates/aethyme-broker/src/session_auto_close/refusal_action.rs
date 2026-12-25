//! The next action a refusal carries for the current thread.

use super::*;

thread_local! {
    /// The structured action of the last refusal built on this thread, for
    /// the `--json` error envelope.
    static REFUSAL_ACTION: std::cell::RefCell<Option<serde_json::Value>> =
        const { std::cell::RefCell::new(None) };
}

/// Leave `action` as this thread's structured refusal action.
#[cfg(test)]
pub(crate) fn set_refusal_action_for_test(action: serde_json::Value) {
    REFUSAL_ACTION.with(|cell| *cell.borrow_mut() = Some(action));
}

/// Leave `action` as this thread's structured refusal action: a JSON-mode
/// error then carries it as `error.action` (a preparation refused for a busy
/// shared cache says when to retry, instead of leaving the agent to poll).
pub(crate) fn set_refusal_action(action: serde_json::Value) {
    REFUSAL_ACTION.with(|cell| *cell.borrow_mut() = Some(action));
}

/// Forget any structured refusal action left on this thread.
pub(crate) fn clear_refusal_action() {
    REFUSAL_ACTION.with(|cell| *cell.borrow_mut() = None);
}

/// Take the structured action of the last refusal built on this thread.
pub(crate) fn take_refusal_action() -> Option<serde_json::Value> {
    REFUSAL_ACTION.with(|cell| cell.borrow_mut().take())
}
