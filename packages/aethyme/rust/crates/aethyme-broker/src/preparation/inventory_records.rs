//! Recording a shared cache inventory.

use super::*;

/// The budget inventory's outcome, as reported in the operation summary.
fn shared_cache_inventory_outcome(inventory: SharedCacheInventory, budget: u64) -> &'static str {
    match inventory {
        SharedCacheInventory::Absent => "absent",
        SharedCacheInventory::Complete { bytes } if bytes <= budget => "within_budget",
        SharedCacheInventory::Complete { .. } | SharedCacheInventory::OverBudget { .. } => {
            "over_budget"
        }
        SharedCacheInventory::BoundedIncomplete {
            observed_bytes_lower_bound,
            ..
        } if observed_bytes_lower_bound > budget => "over_budget",
        SharedCacheInventory::BoundedIncomplete {
            limit: SharedCacheInventoryLimit::Time,
            ..
        } => "inconclusive_time_limit",
        SharedCacheInventory::BoundedIncomplete {
            limit: SharedCacheInventoryLimit::Entries,
            ..
        } => "inconclusive_entry_limit",
    }
}

/// Count the budget inventory's outcome in the command metric and the
/// operation summary, so a kept unmeasurable store is told apart from a
/// measured one.
pub(super) fn record_shared_cache_inventory(
    inventory: SharedCacheInventory,
    budget: u64,
    background: bool,
) {
    let outcome = match (
        shared_cache_inventory_outcome(inventory, budget),
        background,
    ) {
        // A decision taken from a background measurement says so.
        ("absent" | "within_budget", true) => "within_budget_background",
        ("over_budget", true) => "over_budget_background",
        (outcome, _) => outcome,
    };
    cache_activity::set_outcome(outcome);
    crate::phase_telemetry::add(
        match outcome {
            "absent" => "shared_cache_inventory_absent",
            "within_budget" => "shared_cache_inventory_within_budget",
            "over_budget" => "shared_cache_inventory_over_budget",
            "within_budget_background" => "shared_cache_inventory_within_budget_background",
            "over_budget_background" => "shared_cache_inventory_over_budget_background",
            "inconclusive_time_limit" => "shared_cache_inventory_inconclusive_time_limit",
            _ => "shared_cache_inventory_inconclusive_entry_limit",
        },
        Duration::ZERO,
    );
}
