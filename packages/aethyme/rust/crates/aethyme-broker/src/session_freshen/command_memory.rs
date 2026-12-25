//! What earlier steps of this command learned.

use super::*;

/// Whether freshening, earlier in this same command, fetched `tracking_ref`.
/// That fetch is the push's own: it counts as the fetch the push would make,
/// so the push neither repeats it nor reports a reused one.
pub(crate) fn fetched_by_freshening(tracking_ref: &str) -> bool {
    FETCHED_BY_FRESHENING.with(|slot| slot.borrow().as_deref() == Some(tracking_ref))
}

/// Forget a fetch an earlier command on this thread freshened with.
pub(crate) fn forget_freshening_fetch() {
    FETCHED_BY_FRESHENING.with(|slot| *slot.borrow_mut() = None);
}

/// Take the report of this thread's last conflict refusal, if any.
pub(crate) fn take_refusal_report() -> Option<FreshenReport> {
    LAST_REFUSAL.with(|slot| slot.borrow_mut().take())
}
