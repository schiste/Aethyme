//! Which gate caches are leased.

use super::*;

/// Gate cache keys a live lease holds, per repository; `None` when the
/// registry cannot be read.
pub fn leased_gate_caches(registry: &Path) -> Option<BTreeSet<(String, String)>> {
    if !registry.is_file() {
        return None;
    }
    let coordinator = crate::HostResourceCoordinator::open_read_only(registry).ok()?;
    let leases = coordinator.list(false).ok()?;
    let prefix = crate::gates::managed_cache_lease_name("", "");
    let mut held = BTreeSet::new();
    for lease in leases {
        for allocation in &lease.allocations {
            if allocation.kind != "exclusive_key" {
                continue;
            }
            // `aethyme-gate-cache:<repository>:<key>`.
            if let Some(rest) = allocation.value.strip_prefix(prefix.trim_end_matches(':'))
                && let Some((repository, key)) = rest.trim_start_matches(':').split_once(':')
            {
                held.insert((repository.to_string(), key.to_string()));
            }
        }
    }
    Some(held)
}
