//! The cleanup plan from a scan of the checkouts.

use super::*;

impl Broker {
    /// A recorded-size pass is bounded by [`HEALTH_CHECK_ELIGIBILITY_BUDGET`];
    /// a measuring pass, the only one whose digest authorizes removal, always
    /// inspects every worktree.
    pub(crate) fn cleanup_plan_scanned(
        &self,
        scan: crate::SizeScan,
    ) -> Result<CleanupPlan, BrokerOpError> {
        let budget = (!scan.measures()).then_some(HEALTH_CHECK_ELIGIBILITY_BUDGET);
        self.cleanup_plan_scanned_within(scan, budget)
    }

    pub(crate) fn cleanup_plan_scanned_within(
        &self,
        scan: crate::SizeScan,
        budget: Option<std::time::Duration>,
    ) -> Result<CleanupPlan, BrokerOpError> {
        let mut landing_cache = crate::representation::LandingVerdictCache::default();
        self.cleanup_plan_scanned_within_and_cache(scan, budget, &mut landing_cache)
    }

    pub(crate) fn cleanup_plan_scanned_until(
        &self,
        scan: crate::SizeScan,
        deadline: std::time::Instant,
    ) -> Result<(CleanupPlan, bool), BrokerOpError> {
        let mut landing_cache = crate::representation::LandingVerdictCache::default();
        let budget_label = (!scan.measures()).then_some(HEALTH_CHECK_ELIGIBILITY_BUDGET);
        let records = crate::measurement::load_size_records_until(&self.main_root, deadline);
        let records_complete = records.is_some();
        let plan = self.cleanup_plan_scanned_core(
            scan,
            Some(deadline),
            budget_label,
            &mut landing_cache,
            records.unwrap_or_default(),
            records_complete,
            None,
        )?;
        Ok((plan, records_complete))
    }

    pub(crate) fn cleanup_plan_scanned_within_and_cache(
        &self,
        scan: crate::SizeScan,
        budget: Option<std::time::Duration>,
        landing_cache: &mut crate::representation::LandingVerdictCache,
    ) -> Result<CleanupPlan, BrokerOpError> {
        debug_assert!(
            budget.is_none() || !scan.measures(),
            "a measuring plan authorizes removal and must inspect every worktree"
        );
        let deadline = budget.map(|budget| std::time::Instant::now() + budget);
        self.cleanup_plan_scanned_core(
            scan,
            deadline,
            budget,
            landing_cache,
            crate::measurement::load_size_records(&self.main_root),
            true,
            None,
        )
    }
}
