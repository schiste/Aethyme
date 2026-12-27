//! The scan behind every scanned cleanup plan.

use super::*;

impl Broker {
    #[allow(clippy::too_many_arguments)] // The scan inputs and optional scope are independently supplied.
    pub(super) fn cleanup_plan_scanned_core(
        &self,
        scan: crate::SizeScan,
        deadline: Option<std::time::Instant>,
        budget: Option<std::time::Duration>,
        landing_cache: &mut crate::representation::LandingVerdictCache,
        mut records: crate::measurement::SizeRecords,
        records_complete: bool,
        scope: Option<(i64, i64, u32)>,
    ) -> Result<CleanupPlan, BrokerOpError> {
        let _span = crate::phase_telemetry::span("cleanup_plan");
        // Cleared on every exit below, including an error return.
        struct ClearOnDrop<'a>(&'a std::cell::Cell<Option<std::time::Instant>>);
        impl Drop for ClearOnDrop<'_> {
            fn drop(&mut self) {
                self.0.set(None);
            }
        }
        self.landing_deadline.set(deadline);
        let _clear_landing_deadline = ClearOnDrop(&self.landing_deadline);
        let _remote_heads = self.remote_heads_pass();
        let target_snapshot = self.cleanup_target_snapshot();
        let mut plan = CleanupPlan {
            target_snapshot: target_snapshot.refs.clone(),
            closed_before_ms: scope.map(|s| s.0),
            after_session: scope.map(|s| s.1),
            batch_limit: scope.map(|s| s.2),
            ..CleanupPlan::default()
        };
        let mut retained = crate::MeasuredTotal::default();
        let mut reclaimable = crate::MeasuredTotal::default();
        let mut known = std::collections::BTreeSet::new();
        // One listing instead of one `rev-parse` per session ever recorded:
        // this plan is on `broker status`'s path through `cleanup_retention`.
        let branch_tips = self.repo.local_branch_tips();
        // An incomplete ownership index cannot authorize any candidate. A
        // bounded health report must defer inspection, rather than fail the
        // entire status command. Unbounded removal plans remain strict.
        let live_checkouts = if deadline.is_some() {
            self.cleanup_live_checkout_snapshot_until(deadline)?
        } else {
            Some(self.cleanup_live_checkout_snapshot(deadline)?)
        };
        let mut sessions = self.store.cleaned_sessions()?;
        if let Some((before, after, limit)) = scope {
            // A path may have been reused by a later closed session. Its older
            // row must never make a recently closed checkout eligible.
            let mut latest_by_path = std::collections::HashMap::new();
            for session in &sessions {
                latest_by_path
                    .entry(session.worktree_path.clone())
                    .and_modify(|id: &mut i64| *id = (*id).max(session.id))
                    .or_insert(session.id);
            }
            sessions.retain(|session| {
                latest_by_path.get(&session.worktree_path) == Some(&session.id)
                    && session.origin == SessionOrigin::Spawned
                    && session.id > after
                    && session.closed_at.is_some_and(|closed| closed < before)
                    && Path::new(&session.worktree_path).is_dir()
            });
            sessions.sort_by_key(|session| session.id);
            sessions.truncate(limit as usize);
            plan.batch_last_session = sessions.last().map(|session| session.id);
        }
        for (index, session) in sessions.iter().enumerate() {
            if session.origin != SessionOrigin::Spawned {
                continue;
            }
            if scan.measures()
                && deadline.is_some()
                && (live_checkouts.is_none()
                    || deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline))
            {
                plan.eligibility_not_inspected_count += sessions[index..]
                    .iter()
                    .filter(|session| session.origin == SessionOrigin::Spawned)
                    .count();
                break;
            }
            let mut over_budget = live_checkouts.is_none()
                || deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline);
            let deferred_reason = if scan.measures() {
                "GC plan reached its shared time budget; repeat with `aethyme broker gc plan --full-scan` for a complete inspection".to_owned()
            } else {
                format!(
                    "eligibility not inspected within the {} s health-check budget; run `aethyme broker gc plan` for the full inspection",
                    budget.unwrap_or_default().as_secs()
                )
            };
            let item = if over_budget {
                self.cleanup_item_not_inspected(
                    session,
                    &records,
                    branch_tips.as_ref(),
                    deferred_reason.clone(),
                )
            } else {
                let item = self.cleanup_item_scanned_with_tips(
                    session,
                    scan,
                    &mut records,
                    CleanupInspectionContext {
                        branch_tips: branch_tips.as_ref(),
                        live_checkouts: live_checkouts
                            .as_deref()
                            .expect("an inspected candidate requires a complete ownership index"),
                        delivery_targets: target_snapshot
                            .delivery_targets
                            .as_deref()
                            .map(CleanupDeliveryTargets::Snapshot)
                            .unwrap_or(CleanupDeliveryTargets::SnapshotUnavailable),
                        landing_cache,
                        status_limits: CleanupStatusLimits::new(
                            deadline,
                            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
                            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
                        ),
                        size_deadline: deadline,
                        allow_adopted_path: false,
                    },
                )?;
                if scan.measures()
                    && deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline)
                {
                    plan.eligibility_not_inspected_count += sessions[index..]
                        .iter()
                        .filter(|session| session.origin == SessionOrigin::Spawned)
                        .count();
                    break;
                }
                // A landing search the deadline stopped reads as a failed
                // inspection; it is the budget, so say so instead (#460).
                if item.as_ref().is_some_and(|item| {
                    item.disposition == CleanupDisposition::InspectionFailed || scan.measures()
                }) && deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline)
                {
                    over_budget = true;
                    self.cleanup_item_not_inspected(
                        session,
                        &records,
                        branch_tips.as_ref(),
                        deferred_reason,
                    )
                } else {
                    item
                }
            };
            let Some(item) = item else {
                continue;
            };
            if over_budget {
                plan.eligibility_not_inspected_count += 1;
            }
            known.insert(item.worktree_path.clone());
            if item.worktree_present {
                plan.retained_worktree_count += 1;
            }
            if item.branch_tip.is_some() {
                plan.retained_branch_count += 1;
            }
            let measured_at = records
                .get(&item.worktree_path)
                .map(|record| record.measured_at_ms);
            let eligible = item.eligible();
            match (item.estimated_bytes, measured_at) {
                // A worktree that is gone contributes a known zero and no
                // record; there was nothing to walk.
                (Some(bytes), None) => {
                    retained.add_measured(bytes, i64::MAX);
                    if eligible {
                        reclaimable.add_measured(bytes, i64::MAX);
                    }
                }
                (Some(bytes), Some(at)) => {
                    retained.add_measured(bytes, at);
                    if eligible {
                        reclaimable.add_measured(bytes, at);
                    }
                }
                (None, _) => {
                    retained.add_unmeasured();
                    if eligible {
                        reclaimable.add_unmeasured();
                    }
                }
            }
            if eligible {
                if item.worktree_present {
                    plan.eligible_worktree_count += 1;
                }
                if item.branch_tip.is_some() {
                    plan.eligible_branch_count += 1;
                }
            }
            plan.worktrees.push(item);
        }
        plan.estimated_retained_bytes = retained.bytes;
        plan.estimated_reclaimable_bytes = reclaimable.bytes;
        plan.unmeasured_worktree_count = retained.unmeasured;
        if scan.measures() && records_complete {
            // Only a pass that enumerated everything may prune: a routine
            // check sees whatever subset it asked about.
            if deadline.is_none() && scope.is_none() {
                records.retain_paths(&known);
            }
            crate::warn_unrecorded(
                "save worktree size records",
                crate::measurement::save_size_records(&self.main_root, &records),
            );
            if deadline.is_none() && plan.eligibility_not_inspected_count == 0 {
                let bytes = serde_json::to_vec(&plan)?;
                plan.digest = format!("{:x}", Sha256::digest(bytes));
            }
        }
        // Set after the digest, deliberately. The digest is what an operator
        // confirms and what `cleanup_cleaned_worktrees` re-plans to match, so
        // it must cover what would be removed and nothing else. *When* the
        // sizes were taken is a reporting field; hashing it would make every
        // plan's digest unique to the instant it was built and no confirmation
        // could ever match (#176).
        plan.sizes_measured_at_ms = retained
            .oldest_measured_at_ms
            .filter(|oldest| *oldest != i64::MAX);
        Ok(plan)
    }
}
