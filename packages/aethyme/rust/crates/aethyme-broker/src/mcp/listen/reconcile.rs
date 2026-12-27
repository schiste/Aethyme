use super::*;

/// Combine the host-wide listeners on the port with the ones the group owns.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn reconcile(all: &[bool], owned: &[bool]) -> Listeners {
    if all.is_empty() && !owned.is_empty() {
        // The group holds a listener the host-wide listing, taken just
        // before, does not show: bound between the two snapshots, or hidden
        // from that listing.
        Listeners::Inconsistent(LISTING_EMPTY.into())
    } else if all.is_empty() {
        Listeners::None
    } else if owned.len() < all.len() {
        Listeners::NotOurs
    } else if owned.len() > all.len() {
        // The same race with another listener already shown.
        Listeners::Inconsistent(COUNT_MISMATCH.into())
    } else if all.iter().chain(owned).any(|loopback| !loopback) {
        Listeners::NotLoopback
    } else {
        Listeners::Ours
    }
}
