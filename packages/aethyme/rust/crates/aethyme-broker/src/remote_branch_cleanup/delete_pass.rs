//! Planning and running a pass.

use super::*;

impl Broker {
    /// `gc remote-branches plan`: the decisions for up to `limit` candidates,
    /// with nothing written.
    pub(crate) fn plan_remote_branch_cleanup(
        &mut self,
        limit: Option<usize>,
    ) -> RemoteBranchCleanupReport {
        self.remote_branch_cleanup_pass(limit, false, &GhCliPullRequestReader)
    }

    /// The background worker's pass: skipped unless the policy is on and no
    /// backoff is pending; bounded by the policy; backs off after a failure.
    pub(crate) fn run_remote_branch_cleanup(&mut self) -> Option<RemoteBranchCleanupReport> {
        let (policy, _) = self.remote_branch_policy().ok()?;
        if !policy.delete_merged {
            return None;
        }
        let now = crate::clock::epoch_ms();
        let backoff_until = self
            .store_ref()
            .meta_get(META_BACKOFF_UNTIL)
            .ok()
            .flatten()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        if now < backoff_until {
            let mut report = self.empty_cleanup_report(policy, true);
            report.skipped = Some(format!(
                "backing off after a failed run until {backoff_until} (epoch ms)"
            ));
            return Some(report);
        }
        Some(self.remote_branch_cleanup_pass(None, true, &GhCliPullRequestReader))
    }

    fn remote_branch_cleanup_pass(
        &mut self,
        limit: Option<usize>,
        apply: bool,
        reader: &dyn PullRequestReader,
    ) -> RemoteBranchCleanupReport {
        let (policy, default) = match self.remote_branch_policy() {
            Ok(found) => found,
            Err(error) => {
                let mut report = self.empty_cleanup_report(RemoteBranchPolicy::default(), apply);
                report.skipped = Some(error);
                return report;
            }
        };
        let mut report = self.empty_cleanup_report(policy, apply);
        let target = match self
            .repo_handle()
            .resolve_remote_target(&default.remote, None)
        {
            Ok(target) => target,
            Err(error) => {
                report.skipped = Some(format!("remote {:?}: {error}", default.remote));
                return report;
            }
        };
        report.repository = Some(target.display_slug.clone());
        let limit = limit.unwrap_or(policy.scan_per_run).clamp(1, MAX_PER_RUN);
        // One applying pass at a time: a second one skips.
        let lease = if apply {
            match self.take_cleanup_lease() {
                Some(lease) => Some(lease),
                None => {
                    report.skipped = Some("another remote branch cleanup pass is running".into());
                    return report;
                }
            }
        } else {
            None
        };
        let decisions = match self.remote_branch_decisions(
            limit,
            &default.remote,
            &default.branch,
            &target.display_slug,
            reader,
        ) {
            Ok(decisions) => decisions,
            Err(error) => {
                if apply {
                    self.record_cleanup_failure(&error);
                }
                self.release_cleanup_lease(lease.as_deref());
                report.stopped = Some(error);
                return report;
            }
        };
        let repository = target.display_slug.clone();
        let execution = {
            let mut effects = BrokerCleanupEffects {
                broker: &mut *self,
                reader,
                repository: repository.clone(),
                remote: default.remote.clone(),
                target,
            };
            execute(
                &mut effects,
                &repository,
                decisions,
                policy.max_deletions_per_run,
                apply,
            )
        };
        if apply {
            for item in &execution.items {
                if matches!(
                    item.outcome.as_str(),
                    "deleted" | "absent" | "kept" | "failed"
                ) {
                    crate::warn_unrecorded(
                        "record a remote branch cleanup decision",
                        self.store().record_remote_branch_decision(
                            &crate::store::RemoteBranchDecisionRow {
                                session_id: item.session_id,
                                branch: &item.branch,
                                outcome: &item.outcome,
                                reason: &item.reason,
                                pr_number: item.pr_number,
                                expected_oid: item.expected_oid.as_deref(),
                            },
                        ),
                    );
                }
            }
            self.add_to_counter(META_RETARGETS, execution.retargets);
            self.add_to_counter(META_RETARGETS_SKIPPED, execution.retargets_skipped);
            match &execution.stopped {
                Some(error) => self.record_cleanup_failure(error),
                // An unanswered lookup (a rate limit, an outage) backs off too.
                None if execution.lookup_failures > 0 => self.record_cleanup_failure(&format!(
                    "{} provider lookup(s) failed",
                    execution.lookup_failures
                )),
                None => {
                    crate::warn_unrecorded(
                        "clear the remote branch cleanup backoff",
                        self.store().meta_set(META_CONSECUTIVE_FAILURES, "0"),
                    );
                }
            }
            report.backlog = self
                .store_ref()
                .remote_branch_cleanup_backlog()
                .unwrap_or(0);
            report.totals = self.remote_branch_totals();
        }
        self.release_cleanup_lease(lease.as_deref());
        for item in &execution.items {
            *report.outcomes.entry(item.outcome.clone()).or_default() += 1;
            if item.outcome == "kept" {
                *report
                    .kept_by_reason
                    .entry(item.reason.clone())
                    .or_default() += 1;
            }
        }
        report.items = execution.items;
        report.stopped = execution.stopped;
        report.next_action = cleanup_next_action(&report);
        report
    }
}
