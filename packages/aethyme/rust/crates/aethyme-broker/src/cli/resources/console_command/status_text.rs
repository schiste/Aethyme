//! The text form of `console status`.

use super::*;

pub(super) fn print_status_header(checkout: &ConsoleCheckout) {
    out!("Console mode: {}", checkout.config.mode.as_str());
    out!("Canonical checkout: {}", checkout.main_root.display());
    out!(
        "This checkout: {} ({})",
        checkout.worktree_root.display(),
        if checkout.identity.canonical {
            "canonical"
        } else {
            "agent worktree — not canonical"
        }
    );
    out!(
        "Current revision: {} @ {} ({}, integration: {}{}{})",
        checkout.revision.branch,
        short_sha(&checkout.revision.commit),
        if checkout.revision.dirty {
            "dirty"
        } else {
            "clean"
        },
        checkout.revision.integration_relation.as_str(),
        checkout
            .revision
            .integration_head
            .as_deref()
            .map(|head| format!(" @ {}", short_sha(head)))
            .unwrap_or_default(),
        if checkout.revision.integration_relation == crate::ConsoleIntegrationRelation::Unavailable
        {
            " (ref unavailable)"
        } else {
            ""
        }
    );
}

pub(super) fn print_running_consoles(
    leases: &[crate::HostResourceLease],
    markers: &[crate::ConsoleMarkerRecord],
    canonical_fingerprint: &str,
) {
    if leases.is_empty() {
        out!("Running consoles: none");
    } else {
        out!("Running consoles: {}", leases.len());
        for lease in leases {
            print_running_console(lease, markers, canonical_fingerprint);
        }
    }
}

fn print_running_console(
    lease: &crate::HostResourceLease,
    markers: &[crate::ConsoleMarkerRecord],
    canonical_fingerprint: &str,
) {
    let marker = crate::console_marker_for_lease(markers, lease);
    let health = crate::console_health(lease, marker);
    let revision_label = marker.map_or_else(
        || "marker missing".to_string(),
        |record| {
            format!(
                "{} @ {}{}",
                record.marker.branch,
                short_sha(&record.marker.commit),
                if record.marker.dirty { " (dirty)" } else { "" }
            )
        },
    );
    out!(
        "  {:<10} lease {} port {:<6} pid {:<8} {}{} — {}{} [checkout {}]",
        lease.state.as_str(),
        &lease.lease_id[..12.min(lease.lease_id.len())],
        crate::console_port(lease).unwrap_or("-"),
        lease
            .holder_pid
            .map_or_else(|| "-".into(), |pid| pid.to_string()),
        &lease.worktree_fingerprint[..12.min(lease.worktree_fingerprint.len())],
        if lease.worktree_fingerprint == canonical_fingerprint {
            " (canonical)"
        } else {
            " (worktree)"
        },
        revision_label,
        if marker.is_some_and(|record| record.marker.parallel) {
            " [parallel]"
        } else {
            ""
        },
        health.checkout.as_str(),
    );
    if health.is_stale() {
        out!(
            "    stale: {}; stop with: {}",
            health
                .stale_reasons
                .iter()
                .map(|reason| reason.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            console_stop_command(&lease.lease_id),
        );
    }
}
