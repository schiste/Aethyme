//! The order candidates are taken in.

use super::*;

pub fn order_for(retained_bytes: u64, budget: u64) -> ReclaimOrder {
    if over_budget(retained_bytes, budget) {
        ReclaimOrder::LargestFirst
    } else {
        ReclaimOrder::OldestFirst
    }
}

/// Total ordering, so a plan is byte-identical across runs on unchanged input.
///
/// Both rules fall through to the other criterion and then to `id`. Ties are
/// common -- empty worktrees all measure zero, worktrees closed by one sweep
/// share a timestamp -- and a plan whose order wobbles between runs produces a
/// digest that wobbles with it, which would invalidate an operator's
/// confirmation for no reason at all.
pub fn compare(order: ReclaimOrder, left: &ReclaimRanking, right: &ReclaimRanking) -> Ordering {
    match order {
        ReclaimOrder::OldestFirst => left
            .retained_since_ms
            .cmp(&right.retained_since_ms)
            .then(right.estimated_bytes.cmp(&left.estimated_bytes))
            .then(left.id.cmp(&right.id)),
        ReclaimOrder::LargestFirst => right
            .estimated_bytes
            .cmp(&left.estimated_bytes)
            .then(left.retained_since_ms.cmp(&right.retained_since_ms))
            .then(left.id.cmp(&right.id)),
    }
}

/// Sort in place by `order`, reading each item's ranking facts through `key`.
pub fn sort_by_order<T>(items: &mut [T], order: ReclaimOrder, key: impl Fn(&T) -> ReclaimRanking) {
    items.sort_by(|left, right| compare(order, &key(left), &key(right)));
}
