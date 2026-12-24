//! Reading recorded probes and volumes.

use super::*;

impl Broker {
    /// The last preparation's unverified runtime probes, when there were
    /// any. Read-only: one metadata read.
    pub(crate) fn unverified_runtime_probes(&self) -> Option<UnverifiedRuntimeProbes> {
        self.store_ref()
            .meta_get(UNVERIFIED_RUNTIME_PROBES_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<UnverifiedRuntimeProbes>(&value).ok())
            .filter(|record| !record.runtimes.is_empty())
    }

    /// Runtimes whose probe output changed under an unchanged executable in
    /// the last day. Read-only: one metadata read.
    pub(crate) fn unstable_runtime_probes(&self) -> Option<UnstableRuntimeProbes> {
        self.store_ref()
            .meta_get(UNSTABLE_RUNTIME_PROBES_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<UnstableRuntimeProbes>(&value).ok())
            .filter(|record| now_ms().saturating_sub(record.at_ms) < 24 * 60 * 60 * 1000)
    }

    /// The last preparation's package store, when it was on another volume
    /// than its checkout. Read-only: one metadata read.
    pub(crate) fn package_store_on_other_volume(&self) -> Option<PackageStoreVolumeRecord> {
        self.store_ref()
            .meta_get(PACKAGE_STORE_VOLUME_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<PackageStoreVolumeRecord>(&value).ok())
            .filter(|record| record.other_volume)
    }
}
