//! Building the full status.

use super::*;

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
        let conflicts_started = std::time::Instant::now();
        let promoted_conflicts = if refresh {
            let (conflicts, cut) = self.promoted_conflicts_within(deadline)?;
            if cut {
                budget_cut.push("promoted_conflicts");
            }
            conflicts
        } else {
            Vec::new()
        };
        phase_timings_ms.insert(
            "promoted_conflicts".into(),
            conflicts_started.elapsed().as_millis() as u64,
        );
        let checkouts_started = std::time::Instant::now();
        let checkouts = refresh.then(|| inspect_session_checkouts(&agents, deadline));
        if checkouts.as_ref().is_some_and(|checkouts| {
            checkouts
                .values()
                .any(|inspection| *inspection == CheckoutInspection::NotInspected)
        }) {
            budget_cut.push("dirty_worktrees");
        }
        phase_timings_ms.insert(
            "checkouts".into(),
            checkouts_started.elapsed().as_millis() as u64,
        );
        // Before the drift assessment, the costliest and least urgent phase:
        // it gets whatever budget is left, and a cut there leaves the
        // per-session answers intact.
        let unpushed_started = std::time::Instant::now();
        let unpushed_work = if refresh {
            match self.unpushed_work_within(now_ms, deadline) {
                Ok(report) => report,
                Err(_)
                    if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) =>
                {
                    crate::UnpushedWorkReport {
                        not_inspected_sessions: agents
                            .iter()
                            .map(|agent| agent.session.id)
                            .collect(),
                        ..crate::UnpushedWorkReport::default()
                    }
                }
                Err(error) => return Err(error),
            }
        } else {
            crate::UnpushedWorkReport::default()
        };
        if !unpushed_work.not_inspected_sessions.is_empty() {
            budget_cut.push("unpushed_commits");
        }
        phase_timings_ms.insert(
            "unpushed".into(),
            unpushed_started.elapsed().as_millis() as u64,
        );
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
        let before_deadline =
            || deadline.is_none_or(|deadline| std::time::Instant::now() < deadline);
        let mut refs_incomplete = false;
        let main_head = if before_deadline() {
            match self.repo.head_commit() {
                Ok(head) => head,
                Err(_) => {
                    refs_incomplete = true;
                    String::new()
                }
            }
        } else {
            refs_incomplete = true;
            String::new()
        };
        let (upstream_ref, upstream_head) = if refresh && before_deadline() {
            let upstream = self.repo.tracking_upstream();
            if !before_deadline() {
                refs_incomplete = true;
            }
            upstream
                .map(|(name, commit)| (Some(name), Some(commit)))
                .unwrap_or((None, None))
        } else {
            if refresh {
                refs_incomplete = true;
            }
            (None, None)
        };
        let mut main_ahead_upstream_commits = 0;
        let mut main_behind_upstream_commits = 0;
        if let Some(upstream) = upstream_head.as_deref() {
            if before_deadline() {
                match (
                    self.repo.commit_count_between(upstream, &main_head),
                    self.repo.commit_count_between(&main_head, upstream),
                ) {
                    (Ok(ahead), Ok(behind)) => {
                        main_ahead_upstream_commits = ahead;
                        main_behind_upstream_commits = behind;
                    }
                    _ => refs_incomplete = true,
                }
            } else {
                refs_incomplete = true;
            }
        }
        // Against the published branch, not the checkout: the number answers
        // "what would publishing add to the default branch", which is the only
        // reading anyone acts on.
        let (baseline_ref, baseline_head) = if before_deadline() {
            match self.publication_baseline() {
                Ok(baseline) => baseline,
                Err(_) => {
                    refs_incomplete = true;
                    ("not inspected".into(), String::new())
                }
            }
        } else {
            refs_incomplete = true;
            ("not inspected".into(), String::new())
        };
        let (mut integration_relation, mut integration_ahead_main_commits) = if !refresh {
            (StatusIntegrationRelation::NotChecked, 0)
        } else if !before_deadline() || baseline_head.is_empty() {
            refs_incomplete = true;
            (StatusIntegrationRelation::NotChecked, 0)
        } else if integration_head == baseline_head {
            (StatusIntegrationRelation::CurrentWithMain, 0)
        } else {
            match self
                .repo
                .is_ancestor_checked(&baseline_head, &integration_head)
            {
                Ok(true) if before_deadline() => {
                    match self
                        .repo
                        .commit_count_between(&baseline_head, &integration_head)
                    {
                        Ok(ahead) if before_deadline() => {
                            (StatusIntegrationRelation::AheadOfMain, ahead)
                        }
                        _ => {
                            refs_incomplete = true;
                            (StatusIntegrationRelation::NotChecked, 0)
                        }
                    }
                }
                Ok(false) if before_deadline() => (StatusIntegrationRelation::DivergedFromMain, 0),
                _ => {
                    refs_incomplete = true;
                    (StatusIntegrationRelation::NotChecked, 0)
                }
            }
        };
        if !before_deadline() && refresh {
            refs_incomplete = true;
            integration_relation = StatusIntegrationRelation::NotChecked;
            integration_ahead_main_commits = 0;
        }
        if refs_incomplete {
            budget_cut.push("git_refs");
        }
        let dirty_sessions = checkouts.as_ref().map_or(0, dirty_session_count);
        let overlap_pairs = self.overlap_pairs_snapshot(&overlaps);
        let main_is_ancestor = if refresh && before_deadline() && !main_head.is_empty() {
            let ancestry = if main_head == integration_head {
                Some(true)
            } else {
                self.repo
                    .is_ancestor_checked(&main_head, &integration_head)
                    .ok()
            };
            if !before_deadline() || ancestry.is_none() {
                if !budget_cut.contains(&"git_refs") {
                    budget_cut.push("git_refs");
                }
                false
            } else {
                ancestry.unwrap_or(false)
            }
        } else {
            false
        };
        let ahead_main_commits = if refresh && before_deadline() && !main_head.is_empty() {
            match self
                .repo
                .commit_count_between(&main_head, &integration_head)
            {
                Ok(count) if before_deadline() => count,
                _ => {
                    if !budget_cut.contains(&"git_refs") {
                        budget_cut.push("git_refs");
                    }
                    0
                }
            }
        } else {
            if refresh && !budget_cut.contains(&"git_refs") {
                budget_cut.push("git_refs");
            }
            0
        };
        let summary = status_summary(
            &agents,
            overlaps.len(),
            OverlapPairCounts {
                pairs: overlap_pairs.len(),
                conflicting: overlap_pairs
                    .iter()
                    .filter(|pair| pair.severity == crate::OverlapSeverity::High)
                    .count(),
            },
            promoted_conflicts.len(),
            dirty_sessions,
            &SummaryIntegration {
                branch: integration_branch.clone(),
                head: integration_head.clone(),
                baseline_ref: baseline_ref.clone(),
                baseline_head: baseline_head.clone(),
                relation: integration_relation,
                ahead_baseline_commits: integration_ahead_main_commits,
                main_head: main_head.clone(),
                main_is_ancestor,
                ahead_main_commits,
            },
        );
        let mut advice = self.status_advice(
            &agents,
            &promoted_conflicts,
            &latest_live_queue,
            (&integration_branch, &integration_head),
            (
                promote_config.ignored_promotion_setting.clone(),
                promote_config_warning,
                promote_config.ignored_break_glass_setting.clone(),
            ),
            checkouts.as_ref(),
        );
        if collaboration_fence
            .as_ref()
            .is_some_and(|fence| fence.state == "pending")
        {
            advice.push(StatusAdvice {
                id: "collaboration.fence-pending",
                severity: StatusAdviceSeverity::Warning,
                reason: "collaboration_fence_pending",
                summary: format!(
                    "the committed config requires collaboration capture, but broker.db's \
                     floor is not yet raised to schema {}: binaries older than that can still \
                     open this repository and submit uncaptured work",
                    crate::COLLABORATION_FENCE_SCHEMA
                ),
                session_id: None,
                queue_entry_id: None,
                evidence: Vec::new(),
                commands: vec!["aethyme broker status".into()],
            });
        }
        let integration_contains_upstream = upstream_head.as_deref().and_then(|upstream| {
            if !before_deadline() {
                return None;
            }
            self.repo
                .is_ancestor_checked(upstream, &integration_head)
                .ok()
                .filter(|_| before_deadline())
        });
        if refresh && upstream_head.is_some() && integration_contains_upstream.is_none() {
            budget_cut.push("integration_drift");
        }
        let drift_started = std::time::Instant::now();
        let integration_reconciliation = match (upstream_ref.as_deref(), upstream_head.as_deref()) {
            (Some(upstream_ref), Some(upstream_head))
                if refresh && integration_contains_upstream == Some(false) =>
            {
                match self.assess_integration_drift_within(
                    upstream_ref,
                    upstream_head,
                    &integration_head,
                    deadline,
                ) {
                    Ok(Some(assessment)) => Some(assessment),
                    // Not assessed is not resolved: without an assessment
                    // the drift row below keeps its unassessed severity.
                    Ok(None) => {
                        budget_cut.push("integration_drift");
                        None
                    }
                    Err(_) => {
                        budget_cut.push("integration_drift");
                        None
                    }
                }
            }
            (Some(_), Some(_)) if refresh && integration_contains_upstream.is_none() => {
                if !budget_cut.contains(&"integration_drift") {
                    budget_cut.push("integration_drift");
                }
                None
            }
            _ => None,
        };
        phase_timings_ms.insert(
            "integration_drift".into(),
            drift_started.elapsed().as_millis() as u64,
        );
        if before_deadline() {
            match leftover_integration_advice(
                &self.repo,
                &integration_head,
                (&baseline_ref, &baseline_head),
                integration_reconciliation.as_ref(),
                self.integration_ahead_of_local_default().as_ref(),
            ) {
                Ok(Some(row)) => advice.insert(0, row),
                Ok(None) if !before_deadline() => budget_cut.push("branch_drift"),
                Ok(None) => {}
                Err(_) => budget_cut.push("branch_drift"),
            }
        } else {
            budget_cut.push("branch_drift");
        }
        phase_timings_ms.insert("coordination".into(), started.elapsed().as_millis() as u64);
        let retention_started = std::time::Instant::now();
        let cleanup_retention = self.cleanup_retention_with_audit(now_ms, refresh)?;
        if refresh && cleanup_retention.gate_headroom_deferred {
            budget_cut.push("gate_headroom");
        }
        if refresh && !cleanup_retention.inventory_complete {
            budget_cut.push("cleanup_eligibility");
        }
        if !cleanup_retention.reconciliation.complete {
            budget_cut.push("unclaimed_worktrees");
        }
        phase_timings_ms.insert(
            "retention".into(),
            retention_started.elapsed().as_millis() as u64,
        );
        if !refresh {
            advice.push(StatusAdvice {
                id: "status.recorded-observations", severity: StatusAdviceSeverity::Notice,
                reason: "routine status does not run Git conflict or cleanup eligibility audits",
                summary: "Recorded leases/overlaps only; dirty worktrees, unpushed commits, Git conflicts, branch drift and cleanup eligibility were not checked".into(),
                session_id: None, queue_entry_id: None,
                evidence: vec![format!("oldest recorded size: {:?}", cleanup_retention.sizes_measured_at_ms)],
                commands: vec!["aethyme broker status --refresh".into(), "aethyme broker gc plan".into()],
            });
        }
        if let Some(config_advice) = retention_config_advice(&cleanup_retention.retention_config) {
            advice.insert(0, config_advice);
        }
        // A starved volume is its own row, emitted whether or not this
        // repository retains anything: no gate here can start, which is a
        // reason nothing runs at all rather than a housekeeping backlog, and a
        // repository with nothing retained must not stay silent about it.
        if let Some(headroom_advice) = gate_headroom_advice(
            cleanup_retention.host_available_bytes,
            cleanup_retention.host_volume_probe.as_deref(),
            cleanup_retention.inodes_free,
            cleanup_retention.host_inode_volume_probe.as_deref(),
            crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
        ) {
            advice.insert(0, headroom_advice);
        }
        // Transcript archiving whose session links stayed unreadable for
        // several passes, and the default-on notice that starts the 24-hour
        // first-run wait (no-ops while the host has archiving turned off).
        advice.extend(crate::transcripts::status_advice());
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
        if refresh && cleanup_retention.broker_owned_worktree_count > 0 {
            let count = cleanup_retention.broker_owned_worktree_count;
            let required = crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES;
            advice.push(StatusAdvice {
                id: "cleanup.retained-worktrees",
                severity: cleanup_retention.severity,
                reason: "closed broker-owned worktrees are retained until explicit cleanup",
                // An unmeetable budget is a different situation from a
                // backlog and must not be advised as one: telling an operator
                // to run cleanup when cleanup provably cannot close the gap is
                // how a budget stays a gauge (#176).
                summary: if cleanup_retention.over_retained_bytes_budget
                    && !cleanup_retention.clears_retained_bytes_budget
                {
                    format!(
                        "retained broker storage is {} bytes over the {} byte budget and removing everything currently eligible would reclaim only {}; the budget cannot be met by cleanup alone",
                        cleanup_retention.retained_bytes_deficit,
                        cleanup_retention.retained_bytes_budget,
                        cleanup_retention.estimated_reclaimable_bytes
                    )
                } else {
                    format!(
                        "{count} closed broker-owned {} remain on disk; review reclaimable bytes and remove only eligible worktrees",
                        plural_word(count, "worktree", "worktrees")
                    )
                },
                session_id: None,
                queue_entry_id: None,
                evidence: vec![
                    format!("retained broker-owned worktrees: {count}"),
                    format!(
                        "retained session branches: {}",
                        cleanup_retention.retained_session_branch_count
                    ),
                    format!(
                        "retained/reclaimable bytes: {}/{}",
                        cleanup_retention.estimated_retained_bytes,
                        cleanup_retention.estimated_reclaimable_bytes
                    ),
                    // The budget above is per repository; the disk is not.
                    // Every enrolled repository can sit inside its own budget
                    // while the shared volume is full, so the number that
                    // decides whether work can run belongs next to it — and it
                    // is the same reading `severity` was derived from, so this
                    // line and the advisory's level cannot disagree.
                    {
                        // Gates do not run beside the repository, so name the
                        // directory read: "the disk is full" is not actionable
                        // until the operator knows which disk.
                        let probe = cleanup_retention
                            .host_volume_probe
                            .as_ref()
                            .map(|probe| format!(" at {}", probe.display()))
                            .unwrap_or_default();
                        match cleanup_retention.host_available_bytes {
                            Some(available) if available < required => format!(
                                "host free space{probe}: {} of {} a gate needs to start \
                                 -- sweeps widen and run hourly until it clears",
                                crate::disk_headroom::format_gibibytes(available),
                                crate::disk_headroom::format_gibibytes(required)
                            ),
                            Some(available) => format!(
                                "host free space{probe}: {} (this budget is per repository; \
                                 the volume is shared)",
                                crate::disk_headroom::format_gibibytes(available)
                            ),
                            None => "host free space: unknown".to_string(),
                        }
                    },
                    format!(
                        "blocked/budget bytes: {}/{}{}",
                        cleanup_retention.estimated_blocked_bytes,
                        cleanup_retention.retained_bytes_budget,
                        if cleanup_retention.over_retained_bytes_budget {
                            " (budget exceeded)"
                        } else {
                            ""
                        }
                    ),
                    format!(
                        "budget deficit: {} bytes ({})",
                        cleanup_retention.retained_bytes_deficit,
                        match cleanup_retention.budget_verdict {
                            crate::BudgetVerdict::Unset => "no budget configured",
                            crate::BudgetVerdict::Within => "within budget",
                            crate::BudgetVerdict::Unknown =>
                                "unknown: part of the total was never measured",
                            crate::BudgetVerdict::Over
                                if cleanup_retention.clears_retained_bytes_budget =>
                                "reclaimable work closes the gap",
                            crate::BudgetVerdict::Over =>
                                "not closable by reclaiming eligible worktrees",
                        }
                    ),
                    // Status never walks the trees, so it has to say which of
                    // its numbers are measurements and which are floors.
                    // Reporting a floor as a total is how a budget reads as
                    // satisfied because nobody looked (#176).
                    format!(
                        "size measurement: {}{}",
                        if cleanup_retention.unmeasured_worktree_count == 0 {
                            "complete".to_string()
                        } else {
                            format!(
                                "{} worktree(s) never sized, so byte totals are a floor",
                                cleanup_retention.unmeasured_worktree_count
                            )
                        },
                        match cleanup_retention.sizes_measured_at_ms {
                            Some(measured_at) => format!(
                                "; oldest measurement {} days old",
                                now_ms.saturating_sub(measured_at).max(0) / 86_400_000
                            ),
                            None => String::new(),
                        }
                    ),
                    format!(
                        "oldest closed age/policy: {}/{} days",
                        cleanup_retention.oldest_closed_age_days,
                        cleanup_retention.closed_worktrees_policy_days
                    ),
                    closed_worktree_evidence(&cleanup_retention.closed_worktrees),
                ],
                commands: if cleanup_retention.over_retained_bytes_budget {
                    vec![
                        "aethyme broker gc plan".into(),
                        "aethyme broker gc apply --confirm <sha256-from-plan>".into(),
                    ]
                } else {
                    vec![
                        "aethyme broker finish cleanup --all-cleaned".into(),
                        "aethyme broker finish cleanup --all-cleaned --apply --confirm <sha256-from-plan>"
                            .into(),
                    ]
                },
            });
        }
        // Every other cleanup surface starts from a session row, so a
        // directory no row names is invisible to all of them -- not retained,
        // not reclaimable, not blocked, just absent from the arithmetic. That
        // is how a root grows to 54 directories while the broker reports 38
        // (#176). Naming them is the whole remedy: the broker cannot know what
        // is inside a directory it never created, so nothing here removes.
        let drift = &cleanup_retention.reconciliation;
        if drift.unclaimed_count > 0 {
            let count = drift.unclaimed_count;
            advice.push(StatusAdvice {
                id: "cleanup.unclaimed-worktrees",
                severity: unclaimed_worktree_severity(count),
                reason: "directories under a broker worktree root are claimed by no session",
                summary: format!(
                    "{count} {} under broker worktree roots {} to no session and no cleanup lane can reach {}; inspect and remove by hand",
                    plural_word(count, "directory", "directories"),
                    plural_word(count, "belongs", "belong"),
                    plural_word(count, "it", "them")
                ),
                session_id: None,
                queue_entry_id: None,
                evidence: {
                    let mut evidence = vec![format!(
                        "directories/claimed/unclaimed: {}/{}/{count}",
                        drift.directory_count, drift.claimed_count
                    )];
                    evidence.extend(
                        drift
                            .unclaimed
                            .iter()
                            .take(UNCLAIMED_EVIDENCE_LIMIT)
                            .map(|entry| format!("{} ({})", entry.path, entry.kind)),
                    );
                    if count > UNCLAIMED_EVIDENCE_LIMIT {
                        evidence.push(format!(
                            "... and {} more; `aethyme broker gc plan --json` lists all of them with sizes",
                            count - UNCLAIMED_EVIDENCE_LIMIT
                        ));
                    }
                    evidence
                },
                commands: vec!["aethyme broker gc plan --json".into()],
            });
        }
        // A review a provider refused, said out loud. The ledger has always
        // held these rows; what it could not say was why, so they arrived
        // looking exactly like a review nobody had asked for yet (#173).
        let review_refusals = self
            .store
            .review_refusals(REVIEW_REFUSAL_STATUS_LIMIT)?
            .into_iter()
            .filter_map(|row| {
                let refusal = crate::ReviewRefusal::parse(row.detail.as_deref()?)?;
                Some(ReviewRefusalView {
                    repository: row.repository,
                    pull_request: row.pr_number,
                    review_type: row.review_type,
                    head_commit: row.head_commit,
                    class: refusal.class,
                    text: refusal.text,
                    refused_at: row.updated_at,
                })
            })
            .collect::<Vec<_>>();
        if !review_refusals.is_empty() {
            let count = review_refusals.len();
            // Whether waiting helps is the question the operator in #173 could
            // not answer, so it leads. A spent budget is the class where
            // waiting is not the answer, which is why it is called out apart
            // from the classes where it is.
            let quota = review_refusals
                .iter()
                .filter(|refusal| refusal.class == crate::RefusalClass::QuotaExhausted)
                .count();
            advice.push(StatusAdvice {
                id: "review.provider-refusals",
                severity: if quota > 0 {
                    StatusAdviceSeverity::Warning
                } else {
                    StatusAdviceSeverity::Notice
                },
                reason: "a review provider refused, so those gates cannot clear on their own",
                summary: format!(
                    "{count} refused {} outstanding{}",
                    plural_word(count, "review", "reviews"),
                    if quota > 0 {
                        format!(
                            "; {quota} on exhausted provider quota, which retrying does not clear"
                        )
                    } else {
                        String::new()
                    }
                ),
                session_id: None,
                queue_entry_id: None,
                // The provider's own words, not a paraphrase: the
                // classification is scraped and may be wrong, and the reader
                // needs to be able to see that for themselves.
                evidence: review_refusals
                    .iter()
                    .take(4)
                    .map(|refusal| {
                        format!(
                            "{}#{} {} ({}) at {}: {}",
                            refusal.repository,
                            refusal.pull_request,
                            refusal.review_type,
                            short_commit(&refusal.head_commit),
                            refusal.class.label(),
                            refusal.text
                        )
                    })
                    .collect(),
                commands: review_refusals
                    .first()
                    .map(|refusal| {
                        vec![format!(
                            "aethyme broker advanced review ledger --repo {} --pr {}",
                            refusal.repository, refusal.pull_request
                        )]
                    })
                    .unwrap_or_default(),
            });
        }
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
        // A status that cannot read refs still reports everything else; the
        // unpushed count is context, not a precondition for any command.
        if let Some(row) = budget_cut_advice(
            &budget_cut,
            checkouts.as_ref(),
            &unpushed_work.not_inspected_sessions,
            upstream_ref.as_deref(),
        ) {
            advice.push(row);
        }
        advice.extend(unpushed_work_advice(&unpushed_work, now_ms));
        advice.extend(overlap_pair_advice(&overlap_pairs));
        // Cached listing and local refs only: `status` never calls GitHub.
        if refresh && before_deadline() {
            advice.extend(self.pr_overlap_advice(now_ms));
        } else if refresh {
            budget_cut.push("pr_overlap_refresh");
        } else {
            {
                let _span = crate::phase_telemetry::span("status_recorded_pr_overlap");
                advice.extend(self.recorded_pr_overlap_advice(
                    now_ms,
                    &baseline_head,
                    &baseline_ref,
                ));
            }
        }
        // Several sessions on one PR conflict by construction; name it.
        {
            let _span = crate::phase_telemetry::span("status_duplicate_work");
            advice.extend(self.duplicate_work_advice(&agents));
        }
        {
            let _span = crate::phase_telemetry::span("status_inactive_pr_owner");
            advice.extend(self.inactive_pr_owner_advice(now_ms, &agents));
        }
        // Who is driving a release or another named operation, and whether
        // they still are: two drivers race each other's merges and tags.
        let ownership_claims = {
            let _span = crate::phase_telemetry::span("status_ownership_claims");
            self.ownership_claim_views(&agents, now_ms)?
        };
        advice.extend(crate::ownership::ownership_claim_advice(
            &ownership_claims,
            now_ms,
        ));
        // A worktree stuck mid-merge cannot be classified or submitted.
        advice.extend(crate::overlap_pairs::mid_operation_advice(&agents));
        // The default branch moving under a session: last fetched copy only.
        if refresh && before_deadline() {
            advice.extend(self.behind_main_advice());
        } else if refresh && !budget_cut.contains(&"branch_drift") {
            budget_cut.push("branch_drift");
        }
        // Two sessions on one target: landing the shared edit first keeps
        // both on the default branch instead of chaining one onto the other.
        if refresh && before_deadline() {
            advice.extend(crate::shared_edit_advice::shared_edit_advice(
                &self.repo,
                &agents,
                &overlaps,
                &scope_overlaps,
            ));
        } else if refresh {
            budget_cut.push("shared_edit_classification");
        }
        let in_flight_submits = if refresh {
            crate::submit_progress::in_flight_submits(&self.main_root, now_ms)
        } else {
            crate::submit_progress::in_flight_for_sessions(
                &self.main_root,
                now_ms,
                agents.iter().map(|agent| agent.session.id),
            )
        };
        advice.extend(stalled_submit_advice(&in_flight_submits));
        advice.extend(crate::operations::outcome_journal::outcome_journal_advice(
            self.store_ref(),
            now_ms,
        ));
        let foreign_started = std::time::Instant::now();
        // The main checkout is where agents gather before starting their own
        // sessions, so several of them there is normal, not co-tenancy.
        let main_checkout = self.main_root.to_string_lossy();
        let live_worktrees: Vec<(i64, String)> = agents
            .iter()
            .filter(|agent| {
                matches!(
                    agent.derived_status,
                    SessionStatus::Active | SessionStatus::Idle | SessionStatus::Stale
                ) && agent.session.worktree_path != main_checkout
            })
            .map(|agent| (agent.session.id, agent.session.worktree_path.clone()))
            .collect();
        let foreign = crate::session_holder::foreign_process_advice(&self.store, &live_worktrees);
        let foreign_deferred = foreign.is_none();
        advice.extend(foreign.unwrap_or_default());
        let live_session_ids: Vec<i64> = agents
            .iter()
            .filter(|agent| {
                matches!(
                    agent.derived_status,
                    SessionStatus::Active | SessionStatus::Idle | SessionStatus::Stale
                )
            })
            .map(|agent| agent.session.id)
            .collect();
        advice.extend(crate::install_replacement::advice(
            &self.store,
            &live_session_ids,
            &crate::version::current_binary_build(),
        ));
        phase_timings_ms.insert(
            "foreign_processes".into(),
            foreign_started.elapsed().as_millis() as u64,
        );

        let liveness_started = std::time::Instant::now();
        let leases = self.store.active_leases()?;
        let lease_liveness = crate::lease_liveness::assess(
            &self.store,
            &leases,
            crate::session_holder::ProcessTable::snapshot().as_ref(),
            now_ms,
            crate::lease_liveness::LeaseLivenessPolicy::load(&self.main_root),
        )?;
        phase_timings_ms.insert(
            "lease_liveness".into(),
            liveness_started.elapsed().as_millis() as u64,
        );
        let lease_release_requests: Vec<_> = {
            let _span = crate::phase_telemetry::span("status_lease_release_requests");
            self.status_lease_release_requests(&leases, now_ms)?
        };
        for request in lease_release_requests
            .iter()
            .filter(|request| request.state == crate::lease_requests::RequestState::Pending)
        {
            advice.push(StatusAdvice {
                id: "lease.release-requested",
                severity: StatusAdviceSeverity::Notice,
                reason: "another session asked this session to release a lease",
                summary: format!(
                    "session {} asked session {} to release {} (request {}); optional heads-up, no reply needed; the sender is not waiting and no lease blocks edits: {}",
                    request.requester_session_id,
                    request.holder_session_id,
                    request.path,
                    request.request_id,
                    request.reason
                ),
                session_id: Some(request.holder_session_id),
                queue_entry_id: None,
                evidence: vec![
                    format!("requester: session {}", request.requester_session_id),
                    format!("holder: session {}", request.holder_session_id),
                    format!("state: {}", request.state.as_str()),
                ],
                commands: crate::lease_requests::holder_commands(request),
            });
        }

        phase_timings_ms.insert("build_total".into(), started.elapsed().as_millis() as u64);
        Ok(StatusView {
            deferred_checks: {
                let mut deferred: Vec<String> = if refresh {
                    Vec::new()
                } else {
                    vec![
                        "dirty_worktrees",
                        "unpushed_commits",
                        "promoted_conflicts",
                        "branch_drift",
                        "shared_edit_classification",
                        "pr_overlap_refresh",
                        "cleanup_eligibility",
                    ]
                    .into_iter()
                    .map(String::from)
                    .collect()
                };
                if foreign_deferred {
                    deferred.push("foreign_processes".into());
                }
                // Checks the inspection budget cut short (#460), named as the
                // routine view names the checks it never runs.
                for check in &budget_cut {
                    if !deferred.iter().any(|deferred| deferred == check) {
                        deferred.push((*check).into());
                    }
                }
                deferred.sort();
                deferred.dedup();
                deferred
            },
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
