//! `console status` and `console list`.

use super::*;

pub(super) fn console_status(checkout: &ConsoleCheckout, json: bool) -> Result<(), UsageError> {
    let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
    let leases = crate::console_leases(&coordinator.list(false)?, &checkout.repository);
    let markers = crate::read_console_markers()?;
    let canonical_fingerprint = crate::worktree_fingerprint(&checkout.main_root);
    if json {
        print_status_json(checkout, &leases, &markers, &canonical_fingerprint)
    } else {
        print_status_header(checkout);
        print_running_consoles(&leases, &markers, &canonical_fingerprint);
        Ok(())
    }
}

fn print_status_json(
    checkout: &ConsoleCheckout,
    leases: &[crate::HostResourceLease],
    markers: &[crate::ConsoleMarkerRecord],
    canonical_fingerprint: &str,
) -> Result<(), UsageError> {
    let running: Vec<_> = leases
        .iter()
        .map(|lease| console_status_row(lease, markers, canonical_fingerprint))
        .collect();
    out!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "identity": checkout.identity,
            "canonical_checkout": checkout.main_root,
            "this_checkout": checkout.worktree_root,
            "stale_count": running
                .iter()
                .filter(|row| row["stale"] == serde_json::Value::Bool(true))
                .count(),
            "running": running,
        }))?
    );
    Ok(())
}

/// One running console as `status --json` reports it.
fn console_status_row(
    lease: &crate::HostResourceLease,
    markers: &[crate::ConsoleMarkerRecord],
    canonical_fingerprint: &str,
) -> serde_json::Value {
    let marker = crate::console_marker_for_lease(markers, lease);
    let health = crate::console_health(lease, marker);
    let marker_revision = marker.map(|record| {
        serde_json::json!({
            "branch": record.marker.branch,
            "commit": record.marker.commit,
            "dirty": record.marker.dirty,
            "integration_branch": record.marker.integration_branch,
            "integration_head": record.marker.integration_head,
            "integration_relation": record.marker.integration_relation,
            "ahead_commits": record.marker.ahead_commits,
            "behind_commits": record.marker.behind_commits,
        })
    });
    serde_json::json!({
        "lease_id": lease.lease_id,
        "port": crate::console_port(lease),
        "worktree_fingerprint": lease.worktree_fingerprint,
        "canonical": marker.map_or(
            lease.worktree_fingerprint == canonical_fingerprint,
            |record| record.marker.canonical,
        ),
        "parallel": marker.is_some_and(|record| record.marker.parallel),
        "worktree": marker.map(|record| record.marker.worktree.clone()),
        "branch": marker.map(|record| record.marker.branch.clone()),
        "commit": marker.map(|record| record.marker.commit.clone()),
        "dirty": marker.map(|record| record.marker.dirty),
        "integration_branch": marker.map(|record| record.marker.integration_branch.clone()),
        "integration_head": marker.and_then(|record| record.marker.integration_head.clone()),
        "integration_relation": marker.map(|record| record.marker.integration_relation),
        "ahead_commits": marker.map(|record| record.marker.ahead_commits),
        "behind_commits": marker.map(|record| record.marker.behind_commits),
        "revision": marker_revision,
        "marker": marker.map(|record| serde_json::json!({
            "path": record.path,
            "digest": record.marker.marker_digest,
        })),
        "state": lease.state.as_str(),
        "holder_pid": lease.holder_pid,
        "holder_alive": health.holder_alive,
        "checkout": health.checkout,
        "stale": health.is_stale(),
        "stale_reasons": health.stale_reasons,
        "stop_command": health
            .is_stale()
            .then(|| console_stop_command(&lease.lease_id)),
        "expires_at": lease.expires_at,
    })
}
