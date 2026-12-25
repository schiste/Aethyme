//! Building the brief status.

use super::*;

impl Broker {
    pub(in super::super) fn build_status_brief(
        &self,
        agents: Vec<AgentView>,
        overlaps: Vec<crate::Overlap>,
        now_ms: i64,
    ) -> Result<StatusBrief, BrokerOpError> {
        let started = std::time::Instant::now();
        let mut phase_timings_ms = std::collections::BTreeMap::new();
        let phase_started = std::time::Instant::now();
        let pairs = self.overlap_pairs_snapshot(&overlaps);
        phase_timings_ms.insert(
            "overlap_pairs".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let phase_started = std::time::Instant::now();
        let (promote_config, promote_config_warning, fence) =
            crate::status_reads::with_context(|| {
                let (promote_config, promote_config_warning) =
                    PromoteConfig::load_with_warning(&self.main_root);
                let fence = self.collaboration_fence_state(FenceTrigger::Open);
                (promote_config, promote_config_warning, fence)
            });
        let summary = status_summary(
            &agents,
            overlaps.len(),
            OverlapPairCounts {
                pairs: pairs.len(),
                conflicting: pairs
                    .iter()
                    .filter(|p| p.severity == crate::OverlapSeverity::High)
                    .count(),
            },
            0,
            0,
            &SummaryIntegration {
                branch: promote_config.branch,
                head: String::new(),
                baseline_ref: "not inspected".into(),
                baseline_head: String::new(),
                relation: StatusIntegrationRelation::NotChecked,
                ahead_baseline_commits: 0,
                main_head: String::new(),
                main_is_ancestor: false,
                ahead_main_commits: 0,
            },
        );
        phase_timings_ms.insert("summary".into(), phase_started.elapsed().as_millis() as u64);
        let ids = agents.iter().map(|a| a.session.id).collect::<Vec<_>>();
        let phase_started = std::time::Instant::now();
        let latest = self.store.latest_merge_queue_for_sessions(&ids)?;
        phase_timings_ms.insert(
            "merge_queue".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let phase_started = std::time::Instant::now();
        let mut advice = self.status_advice(
            &agents,
            &[],
            &latest,
            ("", ""),
            (
                promote_config.ignored_promotion_setting.clone(),
                promote_config_warning,
                promote_config.ignored_break_glass_setting.clone(),
            ),
            None,
        );
        phase_timings_ms.insert(
            "status_advice".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let phase_started = std::time::Instant::now();
        if fence.as_ref().is_some_and(|fence| fence.state == "pending") {
            advice.push(StatusAdvice {
                id: "collaboration.fence-pending",
                severity: StatusAdviceSeverity::Warning,
                reason: "collaboration_fence_pending",
                summary:
                    "committed config requires capture; the compatibility floor is still pending"
                        .into(),
                session_id: None,
                queue_entry_id: None,
                evidence: Vec::new(),
                commands: vec!["aethyme broker status --refresh".into()],
            });
        }
        advice.extend(self.blocker_status_advice_snapshot());
        phase_timings_ms.insert(
            "blockers".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let phase_started = std::time::Instant::now();
        advice.extend(stalled_submit_advice(
            &crate::submit_progress::in_flight_for_sessions(
                &self.main_root,
                now_ms,
                agents.iter().map(|agent| agent.session.id),
            ),
        ));
        advice.extend(crate::operations::outcome_journal::outcome_journal_advice(
            self.store_ref(),
            now_ms,
        ));
        phase_timings_ms.insert("submits".into(), phase_started.elapsed().as_millis() as u64);
        let phase_started = std::time::Instant::now();
        advice.extend(overlap_pair_advice(&pairs));
        phase_timings_ms.insert(
            "overlap_advice".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let phase_started = std::time::Instant::now();
        advice.extend(crate::ownership::ownership_claim_advice(
            &self.ownership_claim_views(&agents, now_ms)?,
            now_ms,
        ));
        phase_timings_ms.insert(
            "ownership".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let phase_started = std::time::Instant::now();
        let checkout_capacity = self.checkout_capacity_advice(&agents);
        phase_timings_ms.insert(
            "checkout_capacity".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let checkout_capacity_deferred = match checkout_capacity {
            Ok(row) => {
                advice.extend(row);
                false
            }
            Err(_) => true,
        };
        // The routine (compact and summary) forms show the transcript rows
        // too: the default-on notice must reach the status people read.
        let phase_started = std::time::Instant::now();
        advice.extend(crate::transcripts::status_advice());
        phase_timings_ms.insert(
            "transcripts".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        // Recorded by the last main-checkout sync attempt: one meta read.
        let phase_started = std::time::Instant::now();
        let main_checkout =
            crate::main_checkout_sync::load_current_state(&self.store, &self.main_root, now_ms);
        advice.extend(crate::main_checkout_sync::status_advice(
            &self.store,
            &self.main_root,
            now_ms,
        ));
        advice.extend(crate::merged_branches::status_advice(&self.store));
        advice.extend(crate::cleanup_config::status_advice(&self.store));
        advice.extend(crate::jj_op_history::status_advice(&self.store));
        // Only with `[proof] enabled`; otherwise one config read and nothing.
        advice.extend(crate::proof_lane::status_advice(&self.main_root, now_ms));
        phase_timings_ms.insert(
            "main_checkout".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        advice.push(StatusAdvice {
            id: "status.recorded-observations", severity: StatusAdviceSeverity::Notice,
            reason: "summary reads broker records without scanning Git history or retained checkouts",
            summary: "Recorded leases/overlaps only; Git refs, dirty worktrees, unpushed commits, disk retention and cleanup eligibility were not checked".into(),
            session_id: None, queue_entry_id: None, evidence: Vec::new(),
            commands: vec!["aethyme broker status --refresh".into()],
        });
        let phase_started = std::time::Instant::now();
        let waiters = crate::waiters::current_waiters(&self.main_root, now_ms);
        phase_timings_ms.insert("waiters".into(), phase_started.elapsed().as_millis() as u64);
        let mut brief = StatusBrief {
            phase_timings_ms,
            deferred_checks: vec![
                "git_refs",
                "dirty_worktrees",
                "unpushed_commits",
                "promoted_conflicts",
                "disk_retention",
                "cleanup_eligibility",
                "startup_recovery",
                "checkout_sync",
                "gc_resume",
            ]
            .into_iter()
            .map(String::from)
            .chain(checkout_capacity_deferred.then(|| CHECKOUT_CAPACITY_CHECK.to_string()))
            .collect(),
            leases_refreshed_at_ms: self
                .store
                .meta_get("leases.refreshed_at_ms")?
                .and_then(|v| v.parse().ok()),
            summary,
            advice,
            leases_refreshed: false,
            waiters,
            main_checkout,
            session_churn: crate::session_churn::view(&self.store),
        };
        brief
            .phase_timings_ms
            .insert("build".into(), started.elapsed().as_millis() as u64);
        Ok(brief)
    }
}
