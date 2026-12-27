//! Entry points of a managed-storage reservation.

use super::*;

impl HostResourceCoordinator {
    pub(super) fn reserve_managed_storage_mutation_with_probe<F>(
        &mut self,
        request: &ManagedStorageClaimRequest,
        free_space: F,
        baseline: ManagedStorageMutationBaseline,
    ) -> Result<ManagedStorageReservationResult, HostResourceError>
    where
        F: FnOnce() -> Result<u64, HostResourceError>,
    {
        self.reserve_managed_storage_with_baseline(
            request,
            free_space,
            MAX_MANAGED_STORAGE_ROWS_PER_REPOSITORY,
            Some(baseline),
        )
    }

    // Test fixtures inject free-space readings through the same callback path
    // used by production. These byte helpers are unavailable in non-test builds.
    #[cfg(test)]
    pub(super) fn reserve_managed_storage(
        &mut self,
        request: &ManagedStorageClaimRequest,
        free_bytes: u64,
    ) -> Result<ManagedStorageReservationResult, HostResourceError> {
        self.reserve_managed_storage_with_probe(request, || Ok(free_bytes))
    }

    #[cfg(test)]
    pub(super) fn reserve_managed_storage_with_row_limit(
        &mut self,
        request: &ManagedStorageClaimRequest,
        free_bytes: u64,
        row_limit: i64,
    ) -> Result<ManagedStorageReservationResult, HostResourceError> {
        self.reserve_managed_storage_with_row_limit_and_probe(request, || Ok(free_bytes), row_limit)
    }
}
