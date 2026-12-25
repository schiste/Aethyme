//! The retention report over kept worktrees.

use super::*;

impl Broker {
    /// The retention picture `broker status` shows.
    ///
    /// Deliberately the recorded-size path. Status is the mandated first step
    /// of every session, so it runs constantly; sizing every retained worktree
    /// here is what made the routine check and the five-minute audit the same
    /// code (#176).
    pub(in super::super) fn cleanup_retention(
        &self,
        now_ms: i64,
    ) -> Result<CleanupRetention, BrokerOpError> {
        self.cleanup_retention_with_audit(now_ms, true)
    }

    pub(in super::super) fn cleanup_retention_with_audit(
        &self,
        now_ms: i64,
        audit: bool,
    ) -> Result<CleanupRetention, BrokerOpError> {
        // Each step has its own span: this is all of `broker status`'s
        // `retention` phase, which never reaches the GC plan and its
        // `gc_plan_*` spans (those time `doctor`, `gc plan` and the GC
        // service), so it reported seconds with nothing attributed.
        let step = crate::phase_telemetry::span("cleanup_retention_policy");
        let (policy, retention_config) = match crate::load_retention_policy_report(&self.main_root)
        {
            Ok(report) => (
                report.policy,
                RetentionConfigStatus {
                    warnings: report.warnings,
                    error: None,
                },
            ),
            Err(error) => (
                crate::RetentionPolicy::default(),
                RetentionConfigStatus {
                    warnings: Vec::new(),
                    error: Some(error.to_string()),
                },
            ),
        };
        drop(step);
        let deadline = crate::git::active_git_deadline();
        let step = crate::phase_telemetry::span("cleanup_retention_inventory");
        let (plan, deferred) = if audit {
            let plan = match deadline {
                Some(deadline) => self.cleanup_plan_recorded_until(deadline)?,
                None => self.cleanup_plan_recorded()?,
            };
            let deferred = plan.eligibility_not_inspected_count;
            (plan, deferred)
        } else {
            self.cleanup_plan_observed()?
        };
        drop(step);
        let step = crate::phase_telemetry::span("cleanup_retention_closed_sessions");
        let closed_sessions = self.store.cleaned_sessions()?;
        drop(step);
        let step = crate::phase_telemetry::span("cleanup_retention_inode_summary");
        let (worktree_inodes, worktree_inode_unmeasured, inode_summary_complete) =
            self.recorded_worktree_inode_summary(&closed_sessions, deadline)?;
        drop(step);
        let step = crate::phase_telemetry::span("cleanup_retention_closed_worktrees");
        let closed_worktrees = crate::retention::ClosedWorktreeSummary::from_cleanup(
            &plan,
            &closed_sessions,
            &self.main_root,
        );
        drop(step);
        let step = crate::phase_telemetry::span("cleanup_retention_oldest_closed");
        let mut oldest_closed_at: Option<i64> = None;
        let mut oldest_closed_complete = true;
        for session in &closed_sessions {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                oldest_closed_complete = false;
                break;
            }
            let path = Path::new(&session.worktree_path);
            if let Some(closed_at) = session.closed_at
                && path.exists()
                && !tombstone_at_checkout_path(path)
                && self.is_broker_owned_worktree(session, path)
            {
                oldest_closed_at =
                    Some(oldest_closed_at.map_or(closed_at, |oldest| oldest.min(closed_at)));
            }
        }
        drop(step);
        let oldest_closed_age_days = oldest_closed_at
            .map(|closed_at| now_ms.saturating_sub(closed_at).max(0) as u64 / 86_400_000)
            .unwrap_or_else(|| {
                if oldest_closed_complete {
                    0
                } else {
                    u64::from(policy.closed_worktrees_days)
                }
            });
        // One reading, consumed by both the severity below and the evidence
        // line in the advice that reports it.
        let step = crate::phase_telemetry::span("cleanup_retention_gate_headroom");
        let (gate_headroom, gate_headroom_deferred) = self.gate_headroom();
        drop(step);
        let (host_volume_probe, host_available_bytes) = gate_headroom
            .bytes
            .map(|probe| (Some(probe.path), Some(probe.available)))
            .unwrap_or((None, None));
        let (host_inode_volume_probe, inodes_free) = gate_headroom
            .inodes
            .map(|probe| (Some(probe.path), Some(probe.available)))
            .unwrap_or((None, None));
        let step = crate::phase_telemetry::span("cleanup_retention_reconciliation");
        let reconciliation = self.reconcile_worktree_directories_until(false, deadline)?;
        drop(step);
        let inventory_complete = deferred == 0
            && inode_summary_complete
            && oldest_closed_complete
            && reconciliation.complete;
        let severity = if inventory_complete {
            cleanup_retention_severity(
                plan.retained_worktree_count,
                plan.estimated_retained_bytes,
                oldest_closed_age_days,
                policy.closed_worktrees_days,
                policy.retained_bytes_budget,
            )
        } else {
            StatusAdviceSeverity::Warning
        };
        let estimated_blocked_bytes = plan
            .estimated_retained_bytes
            .saturating_sub(plan.estimated_reclaimable_bytes);
        let retained_total = crate::MeasuredTotal {
            bytes: plan.estimated_retained_bytes,
            measured: plan
                .worktrees
                .len()
                .saturating_sub(plan.unmeasured_worktree_count),
            unmeasured: plan.unmeasured_worktree_count,
            oldest_measured_at_ms: plan.sizes_measured_at_ms,
        };
        let mut retained_total = retained_total;
        retained_total.unmeasured = retained_total
            .unmeasured
            .saturating_add(deferred)
            .saturating_add(usize::from(
                !inode_summary_complete || !oldest_closed_complete || !reconciliation.complete,
            ));
        let budget_verdict = crate::budget_verdict(&retained_total, policy.retained_bytes_budget);
        // Only `Over` asserts that the budget is broken. A floor under the
        // budget is not a pass -- the bytes it skipped are exactly the ones
        // that would have decided it.
        let over_retained_bytes_budget = budget_verdict.exceeded();
        let step = crate::phase_telemetry::span("cleanup_retention_artifact_sweep");
        let (last_artifact_sweep, last_artifact_sweep_error) =
            match self.last_artifact_sweep_report() {
                Ok(report) => (report, None),
                Err(error) => (
                    None,
                    Some(error.to_string().chars().take(240).collect::<String>()),
                ),
            };
        drop(step);
        Ok(CleanupRetention {
            inventory_complete,
            inventory_deferred_sessions: deferred,
            gate_headroom_deferred,
            eligibility_checked: audit,
            broker_owned_worktree_count: plan.retained_worktree_count,
            retained_session_branch_count: plan.retained_branch_count,
            eligible_worktree_count: plan.eligible_worktree_count,
            estimated_retained_bytes: plan.estimated_retained_bytes,
            estimated_reclaimable_bytes: plan.estimated_reclaimable_bytes,
            estimated_blocked_bytes,
            retained_bytes_budget: policy.retained_bytes_budget,
            over_retained_bytes_budget,
            retained_bytes_deficit: crate::reclaim_order::deficit_bytes(
                plan.estimated_retained_bytes,
                policy.retained_bytes_budget,
            ),
            clears_retained_bytes_budget: inventory_complete
                && crate::reclaim_order::clears_budget(
                    plan.estimated_retained_bytes,
                    policy.retained_bytes_budget,
                    plan.estimated_reclaimable_bytes,
                ),
            budget_verdict,
            unmeasured_worktree_count: plan.unmeasured_worktree_count,
            sizes_measured_at_ms: plan.sizes_measured_at_ms,
            oldest_closed_age_days,
            closed_worktrees_policy_days: policy.closed_worktrees_days,
            host_available_bytes,
            host_volume_probe,
            host_inode_volume_probe,
            inodes_free,
            worktree_inodes,
            worktree_inode_unmeasured,
            severity,
            retention_config,
            last_artifact_sweep,
            last_artifact_sweep_error,
            reconciliation,
            closed_worktrees,
        })
    }
}
