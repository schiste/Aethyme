//! Listing lease release requests and lease liveness.

use super::*;

impl Broker {
    /// Liveness of every active lease right now.
    pub fn lease_liveness(
        &self,
        now_ms: i64,
    ) -> Result<Vec<crate::lease_liveness::LeaseLivenessView>, BrokerOpError> {
        crate::lease_liveness::assess(
            &self.store,
            &self.store.active_leases()?,
            crate::session_holder::ProcessTable::snapshot().as_ref(),
            now_ms,
            crate::lease_liveness::LeaseLivenessPolicy::load(&self.main_root),
        )
    }

    /// Every lease release request, with its state (#359).
    pub fn lease_release_requests(
        &self,
    ) -> Result<Vec<crate::lease_requests::LeaseReleaseRequest>, BrokerOpError> {
        let leases = self.store.active_leases()?;
        let paths_by_holder = index_active_lease_paths_by_holder(
            leases
                .iter()
                .map(|lease| (lease.session_id, lease.path.as_str())),
        );
        crate::lease_requests::requests(&self.store, |holder, path| {
            holder_has_overlapping_active_lease(&paths_by_holder, holder, path)
        })
    }

    pub(in super::super) fn status_lease_release_requests(
        &self,
        leases: &[crate::types::Lease],
        now_ms: i64,
    ) -> Result<Vec<crate::lease_requests::LeaseReleaseRequest>, BrokerOpError> {
        let paths_by_holder = index_active_lease_paths_by_holder(
            leases
                .iter()
                .map(|lease| (lease.session_id, lease.path.as_str())),
        );
        crate::lease_requests::status_requests(
            &self.store,
            |holder, path| holder_has_overlapping_active_lease(&paths_by_holder, holder, path),
            now_ms,
        )
    }

    /// Pending requests for routine status, excluding historical resolved work.
    pub(crate) fn pending_lease_release_requests(
        &self,
    ) -> Result<Vec<crate::lease_requests::LeaseReleaseRequest>, BrokerOpError> {
        let leases = self.store.active_leases()?;
        let paths_by_holder = index_active_lease_paths_by_holder(
            leases
                .iter()
                .map(|lease| (lease.session_id, lease.path.as_str())),
        );
        crate::lease_requests::pending_requests(&self.store, |holder, path| {
            holder_has_overlapping_active_lease(&paths_by_holder, holder, path)
        })
    }
}
