//! Recording an inventory outcome.

use super::*;

impl Broker {
    /// Count consecutive budget inventories that could not decide, so a
    /// store that is never measured is surfaced instead of silently kept.
    pub(super) fn record_shared_cache_inventory_outcome(
        &mut self,
        inventory: &cache_activity::PreparationCacheOperationSummary,
    ) {
        let previous = self
            .store_ref()
            .meta_get(SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY)
            .ok()
            .flatten()
            .and_then(|value| {
                serde_json::from_str::<SharedCacheInventoryInconclusive>(&value).ok()
            });
        let inconclusive = inventory
            .outcome
            .is_some_and(|outcome| outcome.starts_with("inconclusive"));
        let record = SharedCacheInventoryInconclusive {
            consecutive: if inconclusive {
                previous.as_ref().map_or(0, |previous| previous.consecutive) + 1
            } else {
                0
            },
            last_at_ms: now_ms(),
            outcome: inventory.outcome.unwrap_or("unknown").to_owned(),
            entries_seen: inventory.items_done,
            bytes_seen: inventory.bytes_observed.unwrap_or(0),
            elapsed_ms: inventory.elapsed_ms,
            // What the background measurement last reported stays with the
            // notice while checks keep being inconclusive.
            background_measurement: if inconclusive {
                previous
                    .as_ref()
                    .and_then(|previous| previous.background_measurement.clone())
            } else {
                None
            },
        };
        if !inconclusive && previous.is_none_or(|previous| previous.consecutive == 0) {
            return;
        }
        let written = serde_json::to_string(&record)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_set(SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY, &value)
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record the shared-cache inventory outcome", written);
    }

    /// The repeated-inconclusive budget record, when it has reached the
    /// advice threshold. Read-only.
    pub(crate) fn shared_cache_inventory_inconclusive(
        &self,
    ) -> Option<SharedCacheInventoryInconclusive> {
        self.store_ref()
            .meta_get(SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<SharedCacheInventoryInconclusive>(&value).ok())
            .filter(|record| record.consecutive >= SHARED_CACHE_INVENTORY_INCONCLUSIVE_ADVICE_AFTER)
    }
}
