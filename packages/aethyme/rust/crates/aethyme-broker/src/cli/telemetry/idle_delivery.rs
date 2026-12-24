//! Delivery polls that found nothing to claim.

/// Set when this invocation was a delivery poll that found nothing to claim
/// (#417). The PR monitor polls on a timer whether or not anything happened,
/// so these empty polls were most of the command history -- 79% of all
/// commands, about 130 an hour overnight with no session working -- and buried
/// the failures the history exists to show. A poll that claims, or fails, is
/// still recorded.
static IDLE_DELIVERY_POLL: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(in super::super) fn mark_idle_delivery_poll() {
    IDLE_DELIVERY_POLL.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a successful invocation should leave no outcome event and no
/// metric line because it was an empty delivery poll.
pub(in super::super) fn idle_delivery_poll(exit: u8) -> bool {
    exit == 0 && IDLE_DELIVERY_POLL.load(std::sync::atomic::Ordering::Relaxed)
}
