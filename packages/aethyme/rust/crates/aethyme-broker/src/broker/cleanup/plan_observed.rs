//! The observed cleanup plan and its routine inventory.

use super::*;

impl Broker {
    /// Inventory only: one branch listing and filesystem existence checks.
    /// No content comparison, directory walk, or deletion authorization.
    pub(in super::super) fn cleanup_plan_observed(
        &self,
    ) -> Result<(CleanupPlan, usize), BrokerOpError> {
        self.cleanup_plan_observed_with_budget(std::time::Duration::from_millis(250))
    }

    pub(in super::super) fn cleanup_plan_observed_with_budget(
        &self,
        budget: std::time::Duration,
    ) -> Result<(CleanupPlan, usize), BrokerOpError> {
        let mut plan = CleanupPlan::default();
        let records = crate::measurement::load_size_records(&self.main_root);
        let Some(tips) = self.repo.local_branch_tips() else {
            return Ok((plan, self.store.cleaned_sessions()?.len()));
        };
        let mut retained = crate::MeasuredTotal::default();
        let sessions = self.store.cleaned_sessions()?;
        let started = std::time::Instant::now();
        let mut deferred = 0;
        let mut missing_roots = std::collections::BTreeSet::new();
        for (index, session) in sessions.iter().enumerate() {
            if started.elapsed() >= budget {
                deferred = sessions.len() - index;
                break;
            }
            if session.origin != SessionOrigin::Spawned {
                continue;
            }
            let Some(item) =
                self.routine_inventory_item(session, &records, &tips, &mut missing_roots)
            else {
                continue;
            };
            let record = records.get(&session.worktree_path);
            if item.worktree_present {
                plan.retained_worktree_count += 1;
            }
            if item.branch_tip.is_some() {
                plan.retained_branch_count += 1;
            }
            match item.estimated_bytes {
                Some(bytes) => retained
                    .add_measured(bytes, record.map(|r| r.measured_at_ms).unwrap_or(i64::MAX)),
                None => retained.add_unmeasured(),
            }
            plan.worktrees.push(item);
        }
        plan.estimated_retained_bytes = retained.bytes;
        plan.unmeasured_worktree_count = retained.unmeasured;
        plan.sizes_measured_at_ms = retained.oldest_measured_at_ms.filter(|at| *at != i64::MAX);
        Ok((plan, deferred))
    }

    // Routine inventory is advisory and has a 250 ms budget. Most rows
    // have lost both their branch and checkout. For a branch alone, a
    // confirmed missing checkout needs only the root ownership check.
    // Share successful checks for this pass only. Existing entries (even
    // dangling symlinks) and uncertain lookups still take the full path.
    pub(super) fn routine_inventory_item(
        &self,
        session: &Session,
        records: &crate::measurement::SizeRecords,
        tips: &std::collections::BTreeMap<String, String>,
        missing_roots: &mut std::collections::BTreeSet<PathBuf>,
    ) -> Option<CleanupWorktreePlan> {
        const REASON: &str = "eligibility not inspected by routine status";
        let path = Path::new(&session.worktree_path);
        if session.origin != SessionOrigin::Spawned || path == self.main_root {
            return None;
        }
        if !matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        {
            return self.cleanup_item_not_inspected(session, records, Some(tips), REASON.into());
        }
        let branch_ref = format!("refs/heads/{}", session.branch);
        let tip = tips.get(&branch_ref)?;
        let parent = path.parent()?;
        if !missing_roots.contains(parent) {
            let _span = crate::phase_telemetry::span("cleanup_retention_missing_root");
            if !self
                .is_broker_owned_worktree_root_checked(session, path)
                .ok()?
            {
                return None;
            }
            missing_roots.insert(parent.to_owned());
        }
        Some(Self::uninspected_entry(
            session,
            records,
            false,
            branch_ref,
            Some(tip.clone()),
            REASON.into(),
        ))
    }

    /// A plan entry for a closed session's worktree that lists what is on
    /// disk without judging eligibility: existence, the branch tip and the
    /// recorded size only. It is never eligible, so it cannot authorize a
    /// removal. `None` when there is nothing left to list.
    pub(in super::super) fn cleanup_item_not_inspected(
        &self,
        session: &Session,
        records: &crate::measurement::SizeRecords,
        tips: Option<&std::collections::BTreeMap<String, String>>,
        reason: String,
    ) -> Option<CleanupWorktreePlan> {
        let path = Path::new(&session.worktree_path);
        if !self.is_broker_owned_worktree(session, path) {
            return None;
        }
        let present = path.exists() && !tombstone_at_checkout_path(path);
        let branch_ref = format!("refs/heads/{}", session.branch);
        let tip = tips.and_then(|tips| tips.get(&branch_ref).cloned());
        if !present && tip.is_none() {
            return None;
        }
        Some(Self::uninspected_entry(
            session, records, present, branch_ref, tip, reason,
        ))
    }
}
