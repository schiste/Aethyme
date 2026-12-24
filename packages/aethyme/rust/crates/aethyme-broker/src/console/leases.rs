//! Console leases and their ports.

use super::*;

/// The console leases this repository currently holds.
///
/// Selection is by resource key rather than by lease naming, so a console is
/// whatever actually reserved a console resource -- an inventory that agreed
/// with the naming convention but not with the reservations would be exactly
/// the kind of plausible-looking evidence this is meant to replace.
pub fn console_leases(
    leases: &[crate::resources::HostResourceLease],
    repository: &str,
) -> Vec<crate::resources::HostResourceLease> {
    leases
        .iter()
        .filter(|lease| lease.repository == repository)
        .filter(|lease| {
            lease.allocations.iter().any(|allocation| {
                matches!(
                    allocation.key.as_str(),
                    CONSOLE_EXCLUSIVE_KEY | CONSOLE_PORT_KEY
                )
            })
        })
        .cloned()
        .collect()
}

/// The port a console lease reserved, when it reserved one.
pub fn console_port(lease: &crate::resources::HostResourceLease) -> Option<&str> {
    lease
        .allocations
        .iter()
        .find(|allocation| allocation.key == CONSOLE_PORT_KEY)
        .map(|allocation| allocation.value.as_str())
}
