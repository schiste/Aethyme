//! Who holds a console lease.

use super::*;

/// Compare the holder's start time with the lease's grant time.
pub fn console_holder_identity(lease: &HostResourceLease) -> ConsoleHolderIdentity {
    let Some(started) = lease
        .holder_pid
        .and_then(|pid| crate::gates::process_started_at_ms(pid as i32))
    else {
        return ConsoleHolderIdentity::Unproven;
    };
    // One second of slack absorbs clock granularity between the two.
    if started > lease.created_at.saturating_add(1_000) {
        ConsoleHolderIdentity::Replaced
    } else {
        ConsoleHolderIdentity::Proven
    }
}

/// Whether the holder is proven to be a reused pid. `false` does not prove
/// the holder is the lease's process; anything that signals it must require
/// [`ConsoleHolderIdentity::Proven`] from [`console_holder_identity`].
pub fn console_holder_replaced(lease: &HostResourceLease) -> bool {
    console_holder_identity(lease) == ConsoleHolderIdentity::Replaced
}
