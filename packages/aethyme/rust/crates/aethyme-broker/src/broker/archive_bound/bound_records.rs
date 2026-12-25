//! Recording and reading the last bound pass.

use super::*;

impl Broker {
    /// Run the bound and record what it measured in the storage ledger.
    pub(crate) fn record_recovery_archive_bound(&self, deadline: Instant) {
        let mut usage = self.enforce_recovery_archive_bound(deadline);
        let Some(host_state) = self.storage_context().host_state_dir.as_deref() else {
            return;
        };
        let repository = self.main_root().to_string_lossy().into_owned();
        if let Some(previous) =
            crate::storage_ledger::recovery_archive_usage(host_state).get(&repository)
        {
            usage.evicted_total = previous.evicted_total.saturating_add(usage.evicted);
            usage.evicted_bytes_total = previous
                .evicted_bytes_total
                .saturating_add(usage.evicted_bytes);
        } else {
            usage.evicted_total = usage.evicted;
            usage.evicted_bytes_total = usage.evicted_bytes;
        }
        crate::warn_unrecorded(
            "record recovery archive usage in the storage ledger",
            crate::storage_ledger::record_recovery_archive_usage(host_state, &repository, usage),
        );
    }

    /// This repository's last recorded bound pass; `None` when none is
    /// recorded.
    pub(crate) fn last_recovery_archive_bound(&self) -> Option<LastArchiveBound> {
        let host_state = self.storage_context().host_state_dir.as_deref()?;
        let repository = self.main_root().to_string_lossy().into_owned();
        crate::storage_ledger::recovery_archive_usage(host_state)
            .get(&repository)
            .map(|usage| LastArchiveBound {
                observed_at_ms: usage.observed_at_ms,
                over_bound: usage.over_bound,
                partial: usage.partial,
                total_known: usage.total_known,
                only_pool_absent: usage.only_pool_absent,
                eviction_unfinished: usage.eviction_unfinished,
            })
    }
}
