//! The full document as text, one section after another.

use super::*;

mod activity;
mod header;
mod operations;
mod records;
mod sessions;

pub(super) fn print_full_text(status: &crate::StatusView) {
    header::print_refs(status);
    header::print_artifact_sweep(status);
    out!();
    render_status_advice(&status.advice);
    records::print_lease_requests(status);
    records::print_advisories(status);
    records::print_fence(status);
    records::print_exposures(status);
    operations::print_coordinated_operations(status);
    sessions::print_sessions(status);
    sessions::print_explicit_leases(status);
    activity::print_current_queue(status);
    activity::print_submits(status);
    render_waiters(&status.waiters);
    activity::print_history_and_delivery(status);
    print_overlap_warnings(&status.overlap_pairs);
    print_promoted_conflict_warnings(&status.promoted_conflicts);
}
