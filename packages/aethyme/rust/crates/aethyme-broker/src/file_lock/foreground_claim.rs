//! Declining to wait behind a foreground claim.

use super::*;

thread_local! {
    /// Depth of [`ForegroundLifecycleTryClaim`] scopes on this thread.
    static FOREGROUND_TRY_CLAIM: Cell<u32> = const { Cell::new(0) };
}

/// While alive, nonblocking lifecycle claims made on this thread do not yield
/// to queued waiters. For a foreground command that must try the claim without
/// queueing (`broker start` making room at the checkout limit, an operator's
/// explicit apply): it acts for a waiting user, so it is not background work to
/// be deferred. Background lanes never enter it.
pub(crate) struct ForegroundLifecycleTryClaim {
    pub(super) _not_send: std::marker::PhantomData<*const ()>,
}

impl ForegroundLifecycleTryClaim {
    pub(crate) fn enter() -> Self {
        FOREGROUND_TRY_CLAIM.with(|depth| depth.set(depth.get().saturating_add(1)));
        Self {
            _not_send: std::marker::PhantomData,
        }
    }
}

impl Drop for ForegroundLifecycleTryClaim {
    fn drop(&mut self) {
        FOREGROUND_TRY_CLAIM.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

pub(super) fn foreground_try_claim_active() -> bool {
    FOREGROUND_TRY_CLAIM.with(|depth| depth.get() > 0)
}
