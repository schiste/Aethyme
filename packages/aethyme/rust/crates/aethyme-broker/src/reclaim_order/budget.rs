//! Whether a budget is exceeded, and by how much.

use super::*;

/// Whether a budget is set and exceeded.
///
/// A budget of `0` is off, not "no bytes allowed" -- the same convention the
/// rest of the retention policy uses for a disabled limit.
pub fn over_budget(retained_bytes: u64, budget: u64) -> bool {
    budget > 0 && retained_bytes >= budget
}

/// How far over the budget the retained bytes are. `0` when within it or when
/// no budget is set.
pub fn deficit_bytes(retained_bytes: u64, budget: u64) -> u64 {
    if budget == 0 {
        0
    } else {
        retained_bytes.saturating_sub(budget)
    }
}

/// Whether applying everything in a plan would bring retention under budget.
///
/// This is the question the boolean never answered. Being over budget with a
/// plan that closes the gap is a queue of work; being over budget with a plan
/// that cannot is a policy that will never be satisfied, and the two should
/// not read the same.
pub fn clears_budget(retained_bytes: u64, budget: u64, reclaimable_bytes: u64) -> bool {
    if budget == 0 {
        return true;
    }
    retained_bytes.saturating_sub(reclaimable_bytes) < budget
}
