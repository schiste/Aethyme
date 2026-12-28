//! Lease requests, advisories, the collaboration fence and exposures.

use super::*;

pub(super) fn print_lease_requests(status: &crate::StatusView) {
    let lease_waiters: Vec<_> = status
        .lease_release_requests
        .iter()
        .filter(|request| request.state == crate::lease_requests::RequestState::Pending)
        .collect();
    if !lease_waiters.is_empty() {
        out!();
        out!(
            "Lease release requests: {} pending (optional heads-ups: nobody waits for a reply and no lease blocks edits)",
            lease_waiters.len()
        );
        for request in lease_waiters.iter().take(10) {
            let waited = now_ms().saturating_sub(request.requested_at).max(0) as u64 / 1_000;
            out!(
                "  request {}: session {} asked session {} to release {} ({} ago)",
                request.request_id,
                request.requester_session_id,
                request.holder_session_id,
                request.path,
                crate::operations::humanize_duration(waited)
            );
        }
        if lease_waiters.len() > 10 {
            out!(
                "  and {} more pending release requests",
                lease_waiters.len() - 10
            );
        }
    }
}

pub(super) fn print_advisories(status: &crate::StatusView) {
    if !status.outstanding_advisories.is_empty() {
        out!();
        out!(
            "Outstanding advisories: {}",
            status.outstanding_advisories.len()
        );
        for advisory in status.outstanding_advisories.iter().take(10) {
            out!(
                "  {} [{}]: {}",
                advisory.id,
                advisory.severity.as_str(),
                advisory_text(&advisory.identity),
            );
            out!(
                "    inspect: aethyme broker advanced advisories show {}",
                advisory.id
            );
            out!(
                "    acknowledge: aethyme broker advanced advisories ack {}",
                advisory.id
            );
        }
        if status.outstanding_advisories.len() > 10 {
            out!(
                "  and {} more; inspect: aethyme broker advanced advisories list",
                status.outstanding_advisories.len() - 10
            );
        }
    }
}

pub(super) fn print_fence(status: &crate::StatusView) {
    if let Some(fence) = &status.collaboration_fence {
        out!();
        out!(
            "Collaboration fence: broker.db requires schema {} or newer ({}); binaries \
                 older than that cannot open this repository, and this does not lift if \
                 required capture is turned off",
            fence.min_compatible_schema,
            fence.reason
        );
    }
}

pub(super) fn print_exposures(status: &crate::StatusView) {
    if !status.outstanding_entry_exposures.is_empty() {
        out!();
        out!(
            "Publication exposures: {} promoted {} not yet verified on remote main",
            status.outstanding_entry_exposures.len(),
            plural(status.outstanding_entry_exposures.len(), "entry", "entries")
        );
        for exposure in status.outstanding_entry_exposures.iter().take(10) {
            out!(
                "  qid {} @ {}: {} {}",
                exposure.queue_entry_id,
                short_commit(&exposure.promotion_sha),
                exposure.paths.len(),
                plural(exposure.paths.len(), "path", "paths")
            );
        }
        if status.outstanding_entry_exposures.len() > 10 {
            out!(
                "  and {} more",
                status.outstanding_entry_exposures.len() - 10
            );
        }
        out!("  inspect: aethyme broker advanced exposures plan");
    }
}
