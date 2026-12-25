//! The jj operation a catch-up made.

use super::*;

/// Take the jj operation the last catch-up on this thread made.
pub(crate) fn take_jj_catch_up_op() -> Option<MarkedJjOp> {
    LAST_JJ_CATCH_UP_OP.with(|slot| slot.borrow_mut().take())
}

/// Forget any operation recorded by an earlier catch-up on this thread.
pub(crate) fn clear_jj_catch_up_op() {
    LAST_JJ_CATCH_UP_OP.with(|slot| *slot.borrow_mut() = None);
}

/// Whether a strategy makes a jj operation to undo. A merge is made through
/// Git, so no jj operation of it exists (jj only imports it later).
pub(crate) fn strategy_makes_jj_op(strategy: SyncStrategy) -> bool {
    matches!(strategy, SyncStrategy::Rebase)
}

/// A marker unique to one catch-up, set as the operation's username.
pub(crate) fn new_jj_marker() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("aethyme-freshen-{}-{nanos}", std::process::id())
}
