//! Reading release requests.

use super::*;

/// Every release request in the event log, oldest first, with its state.
/// `holds(holder, path)` supplies a current-state fallback when no
/// auditable release event remains for an unresolved request.
pub fn requests(
    store: &BrokerStore,
    holds: impl Fn(i64, &str) -> bool,
) -> Result<Vec<LeaseReleaseRequest>, crate::BrokerOpError> {
    requests_impl(store, holds, RequestView::All)
}

/// Only requests that can still be pending. Resolved requests and requests
/// with no currently held overlapping lease cannot contribute to this view.
pub(crate) fn pending_requests(
    store: &BrokerStore,
    holds: impl Fn(i64, &str) -> bool,
) -> Result<Vec<LeaseReleaseRequest>, crate::BrokerOpError> {
    requests_impl(store, holds, RequestView::Pending(None))
}

pub(crate) fn pending_requests_for_session(
    store: &BrokerStore,
    session_id: i64,
    holds: impl Fn(i64, &str) -> bool,
) -> Result<Vec<LeaseReleaseRequest>, crate::BrokerOpError> {
    requests_impl(store, holds, RequestView::Pending(Some(session_id)))
}

/// Full status includes every pending request and the last day of resolutions.
pub(crate) fn status_requests(
    store: &BrokerStore,
    holds: impl Fn(i64, &str) -> bool,
    now_ms: i64,
) -> Result<Vec<LeaseReleaseRequest>, crate::BrokerOpError> {
    requests_impl(store, holds, RequestView::Status(now_ms))
}
