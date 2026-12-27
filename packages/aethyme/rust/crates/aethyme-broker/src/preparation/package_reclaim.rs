//! Reclaiming the package store.

use super::*;

impl Broker {
    /// Under storage pressure, rotate this repository's shared package store
    /// (only if no preparation holds the cache, alone or shared: the
    /// exclusive request is granted at once or not at all) and record the
    /// storage-recovery request that hands the retired tree to the storage
    /// worker; the caller starts the worker. Returns whether a store was
    /// retired.
    pub(super) fn reclaim_package_store_under_pressure(
        &mut self,
        binding: Option<&crate::broker::PreparationCacheRootBinding>,
        session_id: i64,
        root: &Path,
        digest: &str,
    ) -> bool {
        let Some(binding) = binding else {
            return false;
        };
        let Some(resource_db_path) = self.storage_context().host_resource_db_path.clone() else {
            return false;
        };
        let repository_dir = binding.path.join(repository_identity(self));
        if !repository_dir
            .join(package_store::SHARED_PACKAGE_STORE_DIR)
            .is_dir()
        {
            return false;
        }
        let Ok(mut coordinator) = HostResourceCoordinator::open(&resource_db_path) else {
            return false;
        };
        let Ok(request) = preparation_resource_request(
            self,
            session_id,
            root,
            digest,
            SharedCacheMode::Exclusive,
            1,
        ) else {
            return false;
        };
        let grant = match coordinator.acquire_with_wait(&request, Duration::ZERO, |_| {}) {
            Ok(grant) => grant,
            Err(_) => {
                crate::phase_telemetry::add("package_store_rotation_busy", Duration::ZERO);
                return false;
            }
        };
        let retired = match binding.validate() {
            Ok(()) => package_store::retire_shared_store(&repository_dir)
                .ok()
                .flatten(),
            Err(_) => None,
        };
        crate::warn_unrecorded(
            "release the package-store rotation lease",
            coordinator.release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            ),
        );
        if retired.is_none() {
            return false;
        }
        crate::phase_telemetry::add("package_store_rotated_pressure", Duration::ZERO);
        // The rename freed nothing yet; the removal is the storage worker's
        // (its sweep removes every retired store, paced, outside any
        // command). Until 2026-11-23 this preparation removed it inline for
        // up to 30 s and on the busiest repository still refused after.
        let handed_off = {
            let _span = crate::phase_telemetry::span("package_store_retired_handoff");
            self.persist_storage_recovery_request()
        };
        crate::phase_telemetry::add(
            if handed_off {
                "package_store_retired_handed_to_worker"
            } else {
                "package_store_retired_handoff_failed"
            },
            Duration::ZERO,
        );
        eprintln!(
            "preparation cache: storage is under pressure; rotated this repository's shared package store and handed it to the storage worker for removal"
        );
        true
    }

    /// Remember whether the last preparation's package store shared a volume
    /// with its checkout, so `broker status` can say when sharing is
    /// impossible. One metadata write only when the answer is or was "no".
    pub(super) fn record_package_store_volume(
        &mut self,
        report: Option<&package_store::PackageStoreReport>,
    ) {
        let Some(report) = report else {
            return;
        };
        let Some(same_volume) = report.same_volume else {
            return;
        };
        if same_volume && self.package_store_on_other_volume().is_none() {
            return;
        }
        let record = PackageStoreVolumeRecord {
            other_volume: !same_volume,
            store: report.path.clone(),
            at_ms: now_ms(),
        };
        let written = serde_json::to_string(&record)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_set(PACKAGE_STORE_VOLUME_KEY, &value)
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record the package-store volume", written);
    }
}
