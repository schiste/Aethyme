//! Building the full status.

use super::*;

mod activity;
mod ancestry;
mod deferred;
mod drift;
mod headline;
mod inspections;
mod leases;
mod refs;
mod retained;
mod retention;
mod reviews;
mod unclaimed;
mod work;

use headline::Headline;
use refs::RefFacts;

impl Broker {
    pub(in super::super) fn build_status(
        &self,
        agents: Vec<AgentView>,
        overlaps: Vec<crate::Overlap>,
        (integration_branch, integration_head): (String, String),
        now_ms: i64,
        refresh: bool,
    ) -> Result<StatusView, BrokerOpError> {
        let _span = crate::phase_telemetry::span("status_build");
        let started = std::time::Instant::now();
        let mut phase_timings_ms = std::collections::BTreeMap::new();
        // In a verify-only repository nothing moves integration: submit
        // verifies against the default branch and sessions start from it. Every
        // row below that tells an agent integration may move, has drifted, or
        // needs reconciling is noise there (and some of it is `blocked`), so
        // the mode is read once and gates all of them.
        // The policy reader and compatibility fence both use committed
        // configuration and fail closed when that source cannot be resolved.
        let (promote_config, promote_config_warning, collaboration_fence) =
            crate::status_reads::with_context(|| {
                let (promote_config, promote_config_warning) =
                    PromoteConfig::load_with_warning(&self.main_root);
                let collaboration_fence = self.collaboration_fence_state(FenceTrigger::Open);
                (promote_config, promote_config_warning, collaboration_fence)
            });
        // One deadline for every phase below whose cost grows with sessions
        // and history; each phase that runs out names what it skipped.
        let budget = status_inspection_budget();
        let deadline = crate::git::active_git_deadline().or_else(|| Some(started + budget));
        let _git_deadline = deadline.map(crate::git::limit_git_until);
        let mut budget_cut: Vec<&'static str> = Vec::new();
        let promoted_conflicts = inspections::promoted_conflicts_phase(
            self,
            refresh,
            deadline,
            &mut budget_cut,
            &mut phase_timings_ms,
        )?;
        let checkouts = inspections::checkouts_phase(
            &agents,
            refresh,
            deadline,
            &mut budget_cut,
            &mut phase_timings_ms,
        );
        let unpushed_work = inspections::unpushed_phase(
            self,
            &agents,
            (now_ms, refresh),
            deadline,
            &mut budget_cut,
            &mut phase_timings_ms,
        )?;
        // Declared intent, not yet visible in any diff. Read from the same
        // snapshot as the leases above so both halves of "who else is working
        // on this" describe one moment.
        let (scope_overlaps, scope_overlap_summary) =
            crate::scopes::index::snapshot(&self.store.active_session_scopes()?);
        let queue = self.store.current_merge_queue()?;
        let terminal_counts = self.store.terminal_merge_queue_counts()?;
        // One query for every live session rather than one per session: this
        // is on `status`, which every session runs as its first command.
        let session_ids = agents
            .iter()
            .map(|agent| agent.session.id)
            .collect::<Vec<i64>>();
        let latest_live_queue = self.store.latest_merge_queue_for_sessions(&session_ids)?;
        let refs =
            refs::read_ref_facts(self, &integration_head, refresh, deadline, &mut budget_cut);
        let overlap_pairs = self.overlap_pairs_snapshot(&overlaps);
        let (main_is_ancestor, ahead_main_commits) = ancestry::read_main_ancestry(
            self,
            (&refs.main_head, &integration_head),
            refresh,
            deadline,
            &mut budget_cut,
        );

        let headline = Headline {
            agents: &agents,
            checkouts: checkouts.as_ref(),
            overlap_count: overlaps.len(),
            overlap_pairs: &overlap_pairs,
            promoted_conflicts: &promoted_conflicts,
            integration_branch: &integration_branch,
            integration_head: &integration_head,
            refs: &refs,
            main_is_ancestor,
            ahead_main_commits,
        };
        let summary = headline::summarize(&headline);
        let mut advice = headline::opening_advice(
            self,
            &headline,
            &latest_live_queue,
            &promote_config,
            promote_config_warning,
            collaboration_fence.as_ref(),
        );
        let integration_reconciliation = drift::assess_drift(
            self,
            &refs,
            &integration_head,
            refresh,
            deadline,
            &mut budget_cut,
            &mut phase_timings_ms,
        );
        drift::add_leftover_advice(
            self,
            &refs,
            &integration_head,
            integration_reconciliation.as_ref(),
            deadline,
            &mut advice,
            &mut budget_cut,
        );
        phase_timings_ms.insert("coordination".into(), started.elapsed().as_millis() as u64);
        let cleanup_retention = retention::retention_phase(
            self,
            (now_ms, refresh),
            &mut budget_cut,
            &mut phase_timings_ms,
        )?;
        retention::add_housekeeping_advice(
            self,
            &cleanup_retention,
            (now_ms, refresh),
            &mut advice,
        );
        retained::add_retained_advice(&cleanup_retention, (now_ms, refresh), &mut advice);
        unclaimed::add_unclaimed_advice(&cleanup_retention, &mut advice);
        let review_refusals = reviews::read_refusals(self)?;
        reviews::add_refusal_advice(&review_refusals, &mut advice);
        // Within a repository the lock is held by the running operation; every
        // other unresolved row there is parked behind it. Naming that
        // relationship is the point -- a parked caller cannot say so itself.
        let pending_rows = self.store.pending_coordinated_operations()?;
        let coordinated_operations = pending_operation_views(&pending_rows, now_ms);
        if let Some(stalled) = self.stalled_coordinated_operation_advice(&pending_rows) {
            advice.push(stalled);
        }
        let blocker_report = self.blockers();
        if let Some(unblock) = crate::blockers::status_advice(&blocker_report.blockers) {
            advice.push(unblock);
        }
        work::add_work_advice(
            &budget_cut,
            checkouts.as_ref(),
            &unpushed_work,
            &refs,
            &overlap_pairs,
            now_ms,
            &mut advice,
        );
        work::add_pr_advice(
            self,
            &agents,
            &refs,
            (now_ms, refresh),
            deadline,
            &mut advice,
            &mut budget_cut,
        );
        let ownership_claims = work::add_ownership_advice(self, &agents, now_ms, &mut advice)?;
        work::add_branch_movement_advice(
            self,
            &agents,
            (&overlaps, &scope_overlaps),
            refresh,
            deadline,
            &mut advice,
            &mut budget_cut,
        );
        let in_flight_submits =
            activity::read_submits(self, &agents, (now_ms, refresh), &mut advice);
        let foreign_deferred =
            activity::add_process_advice(self, &agents, &mut advice, &mut phase_timings_ms);
        let (leases, lease_liveness) =
            leases::read_lease_liveness(self, now_ms, &mut phase_timings_ms)?;
        let lease_release_requests =
            leases::read_release_requests(self, &leases, now_ms, &mut advice)?;

        phase_timings_ms.insert("build_total".into(), started.elapsed().as_millis() as u64);
        let RefFacts {
            main_head,
            upstream_ref,
            upstream_head,
            main_ahead_upstream_commits,
            main_behind_upstream_commits,
            baseline_ref,
            baseline_head,
            ..
        } = refs;
        Ok(StatusView {
            deferred_checks: deferred::deferred_checks(refresh, foreign_deferred, &budget_cut),
            leases_refreshed_at_ms: self
                .store
                .meta_get("leases.refreshed_at_ms")?
                .and_then(|v| v.parse().ok()),
            leases_refreshed: refresh,
            phase_timings_ms,
            publication_baseline_ref: baseline_ref,
            publication_baseline_head: baseline_head,
            summary,
            advice,
            outstanding_advisories: self.store.advisories(false)?,
            advisory_delivery: self.store.advisory_delivery_summary()?,
            outstanding_entry_exposures: self.store.outstanding_entry_path_exposures()?,
            collaboration_fence,
            agents,
            leases,
            lease_liveness,
            lease_release_requests,
            overlaps,
            overlap_pairs,
            scope_overlaps,
            scope_overlap_summary,
            ownership_claims,
            promoted_conflicts,
            coordinated_operations,
            queue,
            queue_history: StatusQueueHistory {
                schema_version: crate::MERGE_QUEUE_HISTORY_SCHEMA_VERSION,
                terminal_counts,
                command: "aethyme broker advanced queue history".into(),
            },
            integration_branch,
            integration_head,
            main_head,
            upstream_ref,
            upstream_head,
            main_ahead_upstream_commits,
            main_behind_upstream_commits,
            integration_reconciliation,
            cleanup_retention,
            review_refusals,
            blockers: blocker_report.blockers,
            blocker_sources_unavailable: blocker_report.unavailable,
            unpushed_work,
            in_flight_submits,
            waiters: crate::waiters::current_waiters(&self.main_root, now_ms),
            landed_session_retirement: None,
            capacity_removal: None,
            main_checkout: crate::main_checkout_sync::load_current_state(
                &self.store,
                &self.main_root,
                now_ms,
            ),
            session_churn: crate::session_churn::view(&self.store),
        })
    }
}
