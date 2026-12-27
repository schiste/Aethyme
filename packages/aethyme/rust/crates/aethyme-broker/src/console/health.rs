//! Whether a console is current.

use super::*;

/// Classify a console from its lease, its marker, and a holder liveness probe.
/// Kept free of process probing so every verdict is testable.
pub fn classify_console(
    lease: &HostResourceLease,
    marker: Option<&ConsoleMarkerRecord>,
    holder_alive: Option<bool>,
) -> ConsoleHealth {
    // A worktree directory without its `.git` entry is not a checkout any
    // more: `git worktree remove` can leave ignored build output behind.
    let checkout = marker.map_or(ConsoleCheckoutStatus::Unknown, |record| {
        let worktree = Path::new(&record.marker.worktree);
        if worktree.is_dir() && worktree.join(".git").exists() {
            ConsoleCheckoutStatus::Present
        } else {
            ConsoleCheckoutStatus::Missing
        }
    });
    let mut stale_reasons = Vec::new();
    if checkout == ConsoleCheckoutStatus::Missing {
        stale_reasons.push(ConsoleStaleReason::WorktreeMissing);
    }
    if holder_alive == Some(false) {
        stale_reasons.push(ConsoleStaleReason::HolderGone);
    }
    if lease.state == crate::resources::HostLeaseState::Quarantined {
        stale_reasons.push(ConsoleStaleReason::LeaseExpired);
    }
    ConsoleHealth {
        checkout,
        holder_alive,
        stale_reasons,
    }
}

/// [`classify_console`] with the holder probed on this host.
pub fn console_health(
    lease: &HostResourceLease,
    marker: Option<&ConsoleMarkerRecord>,
) -> ConsoleHealth {
    let holder_alive = lease
        .holder_pid
        .map(|pid| crate::blockers::process_alive(i64::from(pid)));
    classify_console(lease, marker, holder_alive)
}
