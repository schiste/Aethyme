//! Host resource leases as text.

use super::*;

pub(in super::super) fn render_host_lease(lease: &crate::HostResourceLease) {
    out!(
        "{} generation {} — {} until {}",
        lease.lease_id,
        lease.generation,
        lease.state.as_str(),
        lease.expires_at
    );
    for allocation in &lease.allocations {
        out!(
            "  {:<20} {:<14} {}",
            allocation.key,
            allocation.kind,
            allocation.value
        );
    }
}

pub(in super::super) fn render_host_resource_explanation(
    explanation: &crate::HostResourceExplanation,
) {
    out!(
        "Request {} — {}",
        explanation.request_id,
        if explanation.available {
            "available"
        } else {
            "blocked"
        }
    );
    out!(
        "  waitable: {} ({})",
        explanation.wait.waitable,
        explanation.wait.reason
    );
    out!("  action: {}", explanation.wait.action);
    for blocker in &explanation.blockers {
        let conflict = &blocker.conflict;
        out!(
            "  blocker {} [{}] — {}",
            conflict.resource_key,
            conflict.kind,
            conflict.reason
        );
        if let Some(bindable) = blocker.os_bindable {
            out!("    OS port available in requested range: {bindable}");
        }
        if blocker.leases.is_empty() {
            out!("    broker leases: none");
        } else {
            for holder in &blocker.holders {
                out!(
                    "    lease {} generation {} run {} pid {} ({})",
                    holder.lease_id,
                    holder.generation,
                    holder.run_id,
                    holder
                        .holder_pid
                        .map_or_else(|| "-".into(), |pid| pid.to_string()),
                    holder
                        .process_alive
                        .map_or("unknown", |alive| { if alive { "alive" } else { "gone" } })
                );
            }
        }
        out!("    recovery: {}", blocker.recovery);
    }
    if let Some(queue) = &explanation.queue {
        render_queue_report(queue);
    }
}
