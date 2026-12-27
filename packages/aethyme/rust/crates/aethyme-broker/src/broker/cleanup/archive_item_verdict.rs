//! The cleanup verdict of a session being archived first.

use super::*;

impl Broker {
    // Keep the independent archive policy, status budget, and live-checkout proof explicit.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn cleanup_item_for_recovery_archive_with_status_limits_and_live_checkouts(
        &self,
        session: &Session,
        scan: crate::SizeScan,
        records: &mut crate::measurement::SizeRecords,
        status_output_bytes: usize,
        status_path_fields: usize,
        delivery_targets: &[String],
        ancestry_memo: &crate::cleanup_resolve::PlanAncestryMemo,
        allow_adopted_path: bool,
        live_checkouts: &[(i64, crate::auto_cleanup::ResolvedWorktreePath)],
    ) -> Result<Option<CleanupWorktreePlan>, BrokerOpError> {
        self.cleanup_item_for_recovery_archive_with_limits_and_live_checkouts(
            session,
            scan,
            records,
            CleanupStatusLimits::new(
                self.landing_deadline.get(),
                status_output_bytes,
                status_path_fields,
            ),
            delivery_targets,
            Some(ancestry_memo),
            allow_adopted_path,
            live_checkouts,
        )
    }

    pub(super) fn cleanup_item_for_recovery_archive_with_limits(
        &self,
        session: &Session,
        scan: crate::SizeScan,
        records: &mut crate::measurement::SizeRecords,
        status_limits: CleanupStatusLimits,
        delivery_targets: &[String],
        allow_adopted_path: bool,
    ) -> Result<Option<CleanupWorktreePlan>, BrokerOpError> {
        let live_checkouts = self.cleanup_live_checkout_snapshot(Some(status_limits.deadline))?;
        self.cleanup_item_for_recovery_archive_with_limits_and_live_checkouts(
            session,
            scan,
            records,
            status_limits,
            delivery_targets,
            None,
            allow_adopted_path,
            &live_checkouts,
        )
    }

    // Keep the independent archive policy, status budget, and live-checkout proof explicit.
    #[allow(clippy::too_many_arguments)]
    fn cleanup_item_for_recovery_archive_with_limits_and_live_checkouts(
        &self,
        session: &Session,
        scan: crate::SizeScan,
        records: &mut crate::measurement::SizeRecords,
        status_limits: CleanupStatusLimits,
        delivery_targets: &[String],
        ancestry_memo: Option<&crate::cleanup_resolve::PlanAncestryMemo>,
        allow_adopted_path: bool,
        live_checkouts: &[(i64, crate::auto_cleanup::ResolvedWorktreePath)],
    ) -> Result<Option<CleanupWorktreePlan>, BrokerOpError> {
        let mut landing_cache = crate::representation::LandingVerdictCache::default();
        self.cleanup_item_scanned_with_tips(
            session,
            scan,
            records,
            CleanupInspectionContext {
                branch_tips: None,
                live_checkouts,
                delivery_targets: CleanupDeliveryTargets::ArchivePreservation {
                    targets: delivery_targets,
                    ancestry_memo,
                },
                landing_cache: &mut landing_cache,
                status_limits,
                size_deadline: None,
                allow_adopted_path,
            },
        )
    }
}
