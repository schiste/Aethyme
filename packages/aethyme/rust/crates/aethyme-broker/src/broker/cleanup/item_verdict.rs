//! The cleanup verdict of one session.

use super::*;

impl Broker {
    #[cfg(test)]
    pub(in super::super) fn cleanup_item(
        &self,
        session: &Session,
    ) -> Result<Option<CleanupWorktreePlan>, BrokerOpError> {
        let mut records = crate::measurement::SizeRecords::default();
        self.cleanup_item_scanned(session, crate::SizeScan::Measure, &mut records)
    }

    /// One retained worktree, sized according to `scan`.
    ///
    /// `estimated_bytes: None` already meant "the broker does not know", so a
    /// recorded-size pass reuses it rather than inventing a second way to say
    /// so. Everything else here -- git dirtiness, ancestry, provenance -- is
    /// milliseconds and runs either way; the walk is the whole cost (#176).
    pub(crate) fn cleanup_item_scanned(
        &self,
        session: &Session,
        scan: crate::SizeScan,
        records: &mut crate::measurement::SizeRecords,
    ) -> Result<Option<CleanupWorktreePlan>, BrokerOpError> {
        self.cleanup_item_scanned_with_status_limits(
            session,
            scan,
            records,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
        )
    }

    pub(crate) fn cleanup_item_scanned_with_status_limits(
        &self,
        session: &Session,
        scan: crate::SizeScan,
        records: &mut crate::measurement::SizeRecords,
        status_output_bytes: usize,
        status_path_fields: usize,
    ) -> Result<Option<CleanupWorktreePlan>, BrokerOpError> {
        self.cleanup_item_scanned_with_limits(
            session,
            scan,
            records,
            CleanupStatusLimits::new(
                self.landing_deadline.get(),
                status_output_bytes,
                status_path_fields,
            ),
        )
    }

    pub(super) fn cleanup_item_scanned_with_limits(
        &self,
        session: &Session,
        scan: crate::SizeScan,
        records: &mut crate::measurement::SizeRecords,
        status_limits: CleanupStatusLimits,
    ) -> Result<Option<CleanupWorktreePlan>, BrokerOpError> {
        let mut landing_cache = crate::representation::LandingVerdictCache::default();
        let live_checkouts = self.cleanup_live_checkout_snapshot(Some(status_limits.deadline))?;
        self.cleanup_item_scanned_with_tips(
            session,
            scan,
            records,
            CleanupInspectionContext {
                branch_tips: None,
                live_checkouts: &live_checkouts,
                delivery_targets: CleanupDeliveryTargets::Fresh,
                landing_cache: &mut landing_cache,
                status_limits,
                size_deadline: None,
                allow_adopted_path: false,
            },
        )
    }
}
