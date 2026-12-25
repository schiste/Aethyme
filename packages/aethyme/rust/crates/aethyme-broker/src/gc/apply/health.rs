//! What GC health reports.

use super::*;

impl Broker {
    /// The retention summary `doctor`, `certify` and the verify loop report.
    ///
    /// All three run unattended, so this takes the recorded-size path. Its
    /// counts are exact; its byte totals are floors, and `budget_verdict` says
    /// which questions those floors can answer (#176).
    pub fn gc_health(&mut self) -> Result<GcHealth, BrokerOpError> {
        let plan = self.gc_plan_recorded()?;
        self.gc_health_for_plan(plan, None)
    }

    pub(crate) fn gc_health_until(
        &mut self,
        deadline: std::time::Instant,
    ) -> Result<GcHealth, BrokerOpError> {
        let plan = self.gc_plan_scanned_until(crate::SizeScan::Recorded, false, Some(deadline))?;
        self.gc_health_for_plan(plan, Some(deadline))
    }

    pub(in super::super) fn gc_health_for_plan(
        &self,
        mut plan: GcPlan,
        deadline: Option<std::time::Instant>,
    ) -> Result<GcHealth, BrokerOpError> {
        let journal = if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            plan.deferred_checks.push("gc_journal".into());
            None
        } else {
            let _span = crate::phase_telemetry::span("gc_health_journal");
            load_journal(&self.main_root().join(".aethyme/gc-journal.json"))?
        };
        plan.deferred_checks.sort();
        plan.deferred_checks.dedup();
        if !plan.deferred_checks.is_empty() {
            if plan.budget_verdict == crate::BudgetVerdict::Within {
                plan.budget_verdict = crate::BudgetVerdict::Unknown;
            }
            plan.clears_retained_bytes_budget = false;
        }
        let over_retained_bytes_budget = plan.budget_verdict.exceeded();
        Ok(GcHealth {
            deferred_checks: plan.deferred_checks,
            policy: plan.policy,
            retention_config_warnings: plan.retention_config_warnings,
            pending_recovery_digest: journal.map(|journal| journal.digest),
            candidate_rows: plan.rows.len(),
            candidate_files: plan.files.len(),
            candidate_worktrees: plan.worktrees.len(),
            candidate_artifacts: plan.artifacts.len(),
            candidate_orphans: plan.orphans.len(),
            estimated_reclaimable_bytes: plan.estimated_reclaimable_bytes,
            estimated_reclaimable_inodes: plan.estimated_reclaimable_inodes,
            estimated_retained_bytes: plan.estimated_retained_bytes,
            estimated_retained_inodes: plan.estimated_retained_inodes,
            estimated_blocked_bytes: plan.estimated_blocked_bytes,
            estimated_blocked_inodes: plan.estimated_blocked_inodes,
            over_retained_bytes_budget,
            retained_bytes_deficit: plan.retained_bytes_deficit,
            clears_retained_bytes_budget: plan.clears_retained_bytes_budget,
            reclaim_order: plan.reclaim_order,
            budget_verdict: plan.budget_verdict,
            unmeasured_directory_count: plan.unmeasured_directory_count,
            artifact_worktrees_not_scanned: plan.artifact_worktrees_not_scanned,
            sizes_measured_at_ms: plan.sizes_measured_at_ms,
            blockers: plan.blockers.len(),
            unclaimed_worktree_count: plan
                .reconciliation
                .as_ref()
                .map_or(0, |sweep| sweep.unclaimed_count),
            unclaimed_worktree_bytes: plan
                .reconciliation
                .as_ref()
                .map_or(0, |sweep| sweep.unclaimed_bytes),
            closed_worktrees: plan.closed_worktrees,
        })
    }
}
