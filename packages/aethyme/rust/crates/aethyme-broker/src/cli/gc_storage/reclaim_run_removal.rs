//! The `reclaim` command.

use super::*;

pub(in super::super) fn run_reclaim(
    parsed: Parsed,
    action: ReclaimAction,
) -> Result<(), UsageError> {
    let mut broker = open_broker(true)?;
    let root = broker.require_bound_repository_worktree_root("worktree cache reclamation")?;
    let retention_policy = crate::load_retention_policy(broker.main_root())?;
    // This repository's own worktree directory, not the shared container:
    // reclaiming another repository's build output from here would be a
    // surprise, and that repository's broker knows which of its sessions are
    // live while this one does not.
    // Only sessions actually working are protected. An idle or stale session
    // may be one that simply cannot be closed, and those are precisely the
    // worktrees whose build output accumulates.
    let now = now_ms();
    // This command opened a read-only snapshot. Use its non-mutating liveness
    // view and fail closed if that inventory cannot be read; a transition
    // write through `agents()` would fail here and must not erase all guards.
    let active: Vec<std::path::PathBuf> = broker
        .agents_snapshot(now)?
        .into_iter()
        .filter(|agent| agent.derived_status == crate::SessionStatus::Active)
        .map(|agent| std::path::PathBuf::from(agent.session.worktree_path.clone()))
        .collect();
    let recorded_sessions: Vec<_> = broker
        .store()
        .live_sessions()?
        .into_iter()
        .chain(broker.store().cleaned_sessions()?)
        .collect();
    // One session's worktree, so a plan can be reviewed and applied without
    // waiting on every other worktree in the root to hold still -- and
    // without walking them: only that worktree is scanned.
    let scope = match parsed.session {
        None => None,
        Some(session_id) => {
            let session = recorded_sessions
                .iter()
                .find(|session| session.id == session_id)
                .ok_or_else(|| {
                    UsageError::Message(format!(
                        "session {session_id} is not a session of this repository"
                    ))
                })?;
            let worktree = std::path::PathBuf::from(&session.worktree_path);
            match crate::reclaim::worktree_in_root(&root, &worktree) {
                Some(base) => Some((base, true)),
                None => {
                    // Preserve an empty scoped plan for a worktree that has
                    // already been removed from this root. An existing
                    // worktree at another root is an unsupported scope, not
                    // a successful scan with zero candidates.
                    let parent_is_bound_root = worktree.parent().is_some_and(|parent| {
                        parent == root.as_path()
                            || match (parent.canonicalize(), root.canonicalize()) {
                                (Ok(parent), Ok(root)) => parent == root,
                                _ => false,
                            }
                    });
                    if !worktree.is_dir() && parent_is_bound_root {
                        eprintln!(
                            "Note: session {session_id}'s worktree {} is no longer present under {}; nothing to reclaim.",
                            worktree.display(),
                            root.display()
                        );
                        Some((worktree, false))
                    } else {
                        return Err(UsageError::Exit {
                            message: format!(
                                "session {session_id}'s recorded worktree {} is not an available direct child of the repository's bound worktree root {}. Session-scoped reclaim supports only worktrees directly under the current bound root; no plan or cleanup was performed. Inspect the binding with `aethyme broker advanced worktree-root --json`; legacy-root reclamation is unsupported.",
                                worktree.display(),
                                root.display()
                            ),
                            code: crate::exit_status::REFUSED,
                        });
                    }
                }
            }
        }
    };
    // An apply credits what each removal freed and never shows the planned
    // sizes, so it skips measuring every file under every candidate.
    let sizing = if matches!(&action, ReclaimAction::Apply { .. }) {
        crate::reclaim::Sizing::Skip
    } else {
        crate::reclaim::Sizing::Measure
    };
    // A whole-root plan is what an agent reaches for when the disk is low.
    // On the busiest repository it walked every checkout and sized every
    // build tree serially for 8-16+ minutes, from scratch for each agent that
    // asked. It now discovers and sizes within budgets and shares what it
    // measures; a budgeted plan never sizes the root while another plan is
    // doing so, and `--full-scan` lifts both budgets and never waits.
    // Apply is untouched: it never sizes and re-proves every path itself.
    let whole_root_plan = scope.is_none() && matches!(&action, ReclaimAction::Plan);
    let bounded = whole_root_plan && !parsed.full_scan;
    let discovery_budget = bounded.then(reclaim_discovery_budget);
    let sizing_budget = bounded.then(reclaim_sizing_budget);
    let in_flight = if whole_root_plan {
        let alive = |holder: &crate::reclaim::InFlightPlan| {
            crate::reclaim::in_flight_holder_alive(holder, now_ms())
        };
        let me = crate::reclaim::InFlightPlan::current(now);
        match crate::reclaim::claim_in_flight(&root, me, &alive) {
            Ok(claim) => Some(claim),
            Err(error) => {
                eprintln!(
                    "Warning: cannot mark this whole-root reclaim plan as in flight; \
                     measuring without that coordination: {error}"
                );
                None
            }
        }
    } else {
        None
    };
    let discovery_started = std::time::Instant::now();
    let (mut candidates, discovery) = match &scope {
        Some((_, false)) => (Vec::new(), None),
        Some((worktree, true)) => (
            crate::reclaim::scan_worktree(
                worktree,
                &active,
                &retention_policy.artefact_directories,
                sizing,
            ),
            None,
        ),
        None => {
            // A whole-root plan sizes after the protections below, so its
            // sizing budget goes first to what may actually be reclaimed.
            let sizing = if whole_root_plan {
                crate::reclaim::Sizing::Skip
            } else {
                sizing
            };
            let deadline = discovery_budget.map_or_else(
                crate::reclaim::Deadline::never,
                crate::reclaim::Deadline::after,
            );
            let (found, mut discovery) = crate::reclaim::scan_root_within(
                &root,
                &active,
                &retention_policy.artefact_directories,
                sizing,
                &mut || deadline.passed(),
            );
            discovery.budget_ms = discovery_budget.map(duration_ms);
            discovery.elapsed_ms = elapsed_ms(discovery_started);
            (found, Some(discovery))
        }
    };
    let discovery_ms = elapsed_ms(discovery_started);
    let protection_started = std::time::Instant::now();
    // A worktree no session records has no owner who reviewed it, so its
    // artefacts are reported but kept rather than treated as abandoned.
    let recorded: Vec<std::path::PathBuf> = recorded_sessions
        .into_iter()
        .map(|session| std::path::PathBuf::from(session.worktree_path))
        .collect();
    crate::reclaim::protect_unrecorded_worktrees(&mut candidates, &recorded);
    // Session state cannot see a dev server or a build started from a plain
    // shell, nor someone working without the hook; both keep using the build
    // output a quiet session's row would release. Checked at plan and again
    // at apply, so a worktree that came back into use in between keeps it.
    match crate::reclaim::open_file_snapshot_under(&root) {
        crate::reclaim::OpenFileSnapshot::Complete(open_files) => {
            crate::reclaim::protect_worktrees_with_open_file_uses(&mut candidates, &open_files);
        }
        crate::reclaim::OpenFileSnapshot::Incomplete { reason, observed } => {
            crate::reclaim::protect_worktrees_when_open_file_snapshot_is_incomplete(
                &mut candidates,
                &reason,
                &observed,
            );
            eprintln!(
                "Warning: process-use inspection is incomplete; affected cleanup candidates \
                 are kept for safety: {reason}"
            );
        }
    }
    crate::reclaim::protect_recently_worked_worktrees(
        &mut candidates,
        now,
        crate::reclaim::RECENT_WORK_WINDOW_MS,
    );
    let protection_ms = elapsed_ms(protection_started);
    let (sizing_report, sizing_phases) = if whole_root_plan {
        let (report, phases) =
            size_whole_root_plan(&root, &mut candidates, in_flight, sizing_budget);
        (Some(report), phases)
    } else {
        (None, SizingPhases::default())
    };
    let session_flag = parsed
        .session
        .map(|id| format!(" --session {id}"))
        .unwrap_or_default();
    let scope = scope.map(|(worktree, _)| worktree);
    // A plan whose discovery stopped early lists only part of the root. It is
    // shown, but it is not a review: its digest matches no complete scan and
    // no snapshot is saved for it, so apply refuses it.
    let confirmable = discovery.as_ref().is_none_or(|found| found.complete);
    let digest = if confirmable {
        crate::reclaim::plan_digest(&root, scope.as_deref(), &candidates)
    } else {
        crate::reclaim::partial_plan_digest(&root, &candidates)
    };
    let plan = crate::ReclaimPlan {
        digest: digest.clone(),
        root: root.clone(),
        scope: scope.clone(),
        reclaimable_bytes: crate::reclaimable_bytes(&candidates),
        total_bytes: crate::reclaim::measured_bytes(&candidates),
        candidates,
    };
    let gib = |bytes: u64| format!("{:.1} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0));
    match action {
        ReclaimAction::Plan => {
            let details = reclaim_plan_metric_details(
                &plan,
                ReclaimPlanPhases {
                    discovery: discovery.as_ref(),
                    sizing: sizing_report.as_ref(),
                    discovery_ms,
                    protection_ms,
                    sizing_phases,
                    full_scan: parsed.full_scan,
                    confirmable,
                },
            );
            super::super::telemetry::set_command_metric_details(details);
            let snapshot = if confirmable {
                crate::reclaim::save_snapshot(
                    &root,
                    scope.as_deref(),
                    &plan.digest,
                    &plan.candidates,
                )
            } else {
                Ok(())
            };
            if let Err(error) = snapshot {
                eprintln!(
                    "Warning: cannot save reclaim plan review snapshot; continuing with the \
                     digest-bound plan: {error}"
                );
            }
            if parsed.json {
                let view = ReclaimPlanView {
                    plan: &plan,
                    confirmable,
                    discovery: discovery.as_ref(),
                    sizing: sizing_report.as_ref(),
                };
                out!("{}", serde_json::to_string_pretty(&view)?);
            } else {
                // A partial plan's digest confirms nothing, and an agent that
                // copied it into apply would wait out a full apply scan only
                // to be refused. So it is not printed at all; `--json` still
                // carries it beside `"confirmable": false`.
                let title = if confirmable {
                    format!("Reclaim plan {}", plan.digest)
                } else {
                    "Partial reclaim plan (no digest: it cannot be applied)".to_string()
                };
                out!(
                    "{title}: {} reclaimable of {} found",
                    gib(plan.reclaimable_bytes),
                    gib(plan.total_bytes)
                );
                for candidate in plan.candidates.iter().take(20) {
                    let kept = if candidate.reclaimable {
                        String::new()
                    } else {
                        format!("  (kept: {})", candidate.reason)
                    };
                    let size = candidate.bytes.map_or_else(|| "unmeasured".into(), gib);
                    out!("  {size:>10}  {}{kept}", candidate.path.display());
                }
                let notes =
                    reclaim_plan_notes(discovery.as_ref(), sizing_report.as_ref(), now_ms());
                for line in notes {
                    out!("  {line}");
                }
                let unmeasured_reclaimable = plan
                    .candidates
                    .iter()
                    .any(|candidate| candidate.reclaimable && candidate.bytes.is_none());
                if !confirmable {
                    out!(
                        "Not applicable: this plan does not cover the whole root, so it has no digest to confirm; apply accepts only a complete plan's digest."
                    );
                } else if plan.reclaimable_bytes == 0 && !unmeasured_reclaimable {
                    out!("Nothing to reclaim.");
                } else {
                    out!(
                        "Apply with: aethyme broker gc reclaim apply --confirm {}{session_flag}",
                        plan.digest
                    );
                }
            }
        }
        ReclaimAction::Apply { confirm } => {
            // The confirmation authorizes what was reviewed. When the fresh
            // scan decides exactly the same, apply it as is. Otherwise the
            // verified saved review names the authorized paths, and each is
            // removed only if the fresh scan still finds it reclaimable; a
            // change anywhere else in the root no longer voids the review.
            //
            // Every apply that got this far leaves a `reclaim.apply` metric
            // row, refusals included: it is the destructive half.
            let review_started = std::time::Instant::now();
            let mut metric = ReclaimApplyMetric {
                session_scoped: scope.is_some(),
                exact_match: confirm == plan.digest,
                scan_ms: discovery_ms,
                protection_ms,
                review_ms: 0,
                removal_ms: 0,
                candidates_scanned: plan.candidates.len(),
                reviewed_reclaimable: 0,
                withdrawn: 0,
            };
            let mut not_reviewed = Vec::new();
            let mut withdrawn = Vec::new();
            let plan = if confirm == plan.digest {
                metric.reviewed_reclaimable = count_reclaimable(&plan.candidates);
                plan
            } else {
                match crate::reclaim::load_snapshot(&root, &confirm) {
                    // A review covers what it scanned: a one-session review
                    // says nothing about the other worktrees, and a
                    // whole-root review was not made about one session.
                    Ok(Some(reviewed)) if reviewed.scope != scope => {
                        metric.review_ms = elapsed_ms(review_started);
                        metric.record(&plan.candidates, None, Some("scope_mismatch"));
                        let describe = |scope: &Option<std::path::PathBuf>| match scope {
                            Some(worktree) => format!("worktree {}", worktree.display()),
                            None => "the whole worktree root".to_string(),
                        };
                        return Err(UsageError::Message(format!(
                            "confirmation {confirm} reviewed {}, but this apply covers {}; apply it with the same --session it was planned with, or re-run `aethyme broker gc reclaim plan{session_flag}` and review that",
                            describe(&reviewed.scope),
                            describe(&scope)
                        )));
                    }
                    Ok(Some(reviewed)) => {
                        metric.reviewed_reclaimable = reviewed
                            .decisions
                            .iter()
                            .filter(|decision| decision.reclaimable)
                            .count();
                        let narrowed = crate::reclaim::restrict_to_review(
                            &plan.candidates,
                            &reviewed.decisions,
                        );
                        not_reviewed = narrowed.not_reviewed;
                        withdrawn = narrowed.withdrawn;
                        metric.withdrawn = withdrawn.len();
                        crate::ReclaimPlan {
                            digest: confirm.to_string(),
                            root: plan.root,
                            scope: plan.scope,
                            reclaimable_bytes: crate::reclaimable_bytes(&narrowed.candidates),
                            total_bytes: plan.total_bytes,
                            candidates: narrowed.candidates,
                        }
                    }
                    // Without a verified review there is nothing to narrow
                    // to, so only an exact match authorizes deletion.
                    unreadable => {
                        metric.review_ms = elapsed_ms(review_started);
                        let (refusal, detail) = match unreadable {
                            Err(error) => (
                                "review_unreadable",
                                format!(
                                    "the saved review could not be read ({error}); no reviewed decision set can be established"
                                ),
                            ),
                            _ => (
                                "review_unavailable",
                                "the saved review is unavailable; no reviewed decision set can be established".into(),
                            ),
                        };
                        metric.record(&plan.candidates, None, Some(refusal));
                        return Err(UsageError::Message(format!(
                            "confirmation does not match the current plan; re-run `aethyme broker gc reclaim plan{session_flag}` and review it again (reviewed {}, current {}); {}",
                            confirm, plan.digest, detail
                        )));
                    }
                }
            };
            metric.review_ms = elapsed_ms(review_started);
            let apply_root = match broker
                .require_bound_repository_worktree_root("worktree cache reclamation apply")
            {
                Ok(apply_root) => apply_root,
                Err(error) => {
                    metric.record(&plan.candidates, None, Some("root_unbound"));
                    return Err(error.into());
                }
            };
            if apply_root != root {
                metric.record(&plan.candidates, None, Some("root_changed"));
                return Err(UsageError::Message(
                    "the bound worktree root changed while preparing this reclaim; re-run the plan and review it again".into(),
                ));
            }
            let removal_started = std::time::Instant::now();
            let mut outcome = crate::apply_reclaim(&plan);
            metric.removal_ms = elapsed_ms(removal_started);
            withdrawn.append(&mut outcome.skipped);
            outcome.skipped = withdrawn;
            outcome.not_reviewed = not_reviewed;
            metric.record(&plan.candidates, Some(&outcome), None);
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&outcome)?);
            } else {
                out!(
                    "Reclaimed {} from {} director{}",
                    gib(outcome.reclaimed_bytes),
                    outcome.removed.len(),
                    if outcome.removed.len() == 1 {
                        "y"
                    } else {
                        "ies"
                    }
                );
                for skipped in &outcome.skipped {
                    out!("  skipped: {skipped}");
                }
                for path in &outcome.not_reviewed {
                    out!(
                        "  not reviewed, left in place: {} (re-run `aethyme broker gc reclaim plan{session_flag}` to include it)",
                        path.display()
                    );
                }
            }
        }
    }
    Ok(())
}
