//! `broker submit`, `repair`, `queue`, `checkpoint` and `representation`: integrating a session's work.

use super::*;

/// `broker train` assembles the next locally verified JJ batch and opens one
/// draft PR with the versioned audit contract.
pub(super) fn run_train(parsed: Parsed) -> Result<(), UsageError> {
    if !parsed.positional.is_empty() || parsed.session.is_some() {
        return Err(UsageError::Message(
            "train accepts no positional selectors or --session; candidates come from the Verified queue".into(),
        ));
    }
    let mut broker = open_broker(false)?;
    let report = broker.create_integration_train()?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        out!(
            "Train {}: {} session(s)",
            report.train_id,
            report.session_ids.len()
        );
        out!("  branch: {}", report.branch);
        out!("  base: {}", report.base_target_sha);
        for gate in &report.gate_outcomes {
            out!(
                "  gate {}: {} ({} ms)",
                gate.gate,
                gate.status.as_str(),
                gate.duration_ms.unwrap_or_default()
            );
        }
        out!("  pull request: {}", report.pr_url);
    }
    Ok(())
}

pub(super) fn queue_status_is_current(status: crate::MergeStatus) -> bool {
    matches!(
        status,
        crate::MergeStatus::Submitted
            | crate::MergeStatus::Simulating
            | crate::MergeStatus::Conflict
            | crate::MergeStatus::Verified
    )
}

/// The exit code for a submission, text or `--json`.
///
/// A deferred entry is `Submitted`, so `for_submission` alone would call it a
/// success. It is not: the change was never judged, and exit 0 would tell an
/// agent its work was verified. ENVIRONMENT already means "free the resource
/// and retry without changing code".
fn submission_exit_code(outcome: &crate::SubmitOutcome) -> u8 {
    let (code, reason) = if outcome.gate_verification.status
        == crate::SubmissionGateVerificationStatus::Deferred
    {
        (
            crate::exit_status::ENVIRONMENT,
            "gate_verification_deferred",
        )
    } else {
        let code = crate::exit_status::for_submission(outcome.entry.status, &outcome.gate_outcomes);
        let reason = match code {
            crate::exit_status::REFUSED => "submission_conflict",
            crate::exit_status::ENVIRONMENT => "gate_environment_failure",
            crate::exit_status::VERIFICATION_FAILED => "gate_failed",
            _ => "",
        };
        (code, reason)
    };
    if code != crate::exit_status::SUCCESS {
        super::telemetry::set_outcome_reason(reason);
    }
    code
}

pub(super) fn render_queue_history(page: &crate::MergeQueueHistoryPage) {
    if page.entries.is_empty() {
        out!("No terminal merge-queue entries in this page.");
    } else {
        out!("{:<4} {:<4} {:<17} HEAD", "ID", "SID", "STATUS");
        for entry in &page.entries {
            out!(
                "{:<4} {:<4} {:<17} {}",
                entry.id,
                entry.session_id,
                entry.status.as_str(),
                short_commit(&entry.head_commit)
            );
        }
    }
    let summary = page
        .terminal_counts
        .iter()
        .map(|item| format!("{} {}", item.status.as_str(), item.count))
        .collect::<Vec<_>>()
        .join(", ");
    out!(
        "Terminal totals: {}",
        if summary.is_empty() { "none" } else { &summary }
    );
    if let Some(before) = page.next_before_id {
        out!("Next: aethyme broker advanced queue history --before {before}");
    }
}

pub(super) fn render_repair_report(report: &crate::RepairReport) {
    out!(
        "Repair session {}: {}",
        report.session_id,
        report.action.as_str()
    );
    out!("  source: {}", report.source.as_str());
    if let Some(base) = &report.base {
        out!("  base: {}", &base[..12.min(base.len())]);
    }
    if report.pending_commits.is_empty() {
        out!("  pending commits: none");
    } else {
        out!("  pending commits:");
        for commit in &report.pending_commits {
            out!("    - {commit}");
        }
    }
    out!(
        "  leases refreshed: {}",
        if report.leases_refreshed { "yes" } else { "no" }
    );
    if report.affected_gates.is_empty() {
        out!("  affected gates: none");
    } else {
        out!("  affected gates:");
        for gate in &report.affected_gates {
            match &gate.triggered_by {
                Some(path) => out!("    - {} (triggered by {})", gate.gate, path),
                None => out!("    - {} (always runs)", gate.gate),
            }
        }
    }
    out!("  next: {}", report.next_command);
}

/// `representation scan|status|record` -- the lane for work that reached the
/// default branch through a provider-side merge instead of through submit.
/// Scanning is inspection; recording is the deliberate, digest-bound write that
/// lets such a session close (#152).
pub(super) fn run_representation(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .unwrap_or("scan");
    let session = parsed.session.ok_or(UsageError::Message(
        "representation requires --session <id>".into(),
    ))?;
    // Refuse a malformed command before the writable open below, whose
    // startup maintenance a refused command must not trigger.
    match action {
        "scan" | "status" => {}
        "record" if parsed.confirm.is_none() => {
            return Err(UsageError::Message(
                "representation record requires --confirm <sha256>".into(),
            ));
        }
        "record" => {}
        other => {
            return Err(UsageError::Message(format!(
                "unknown representation action {other:?}; expected scan, status, or record"
            )));
        }
    }
    // `record` is the only writer; scanning must not take the write lock.
    let mut broker = open_broker(action != "record")?;
    match action {
        "scan" | "status" => {
            let scan = broker.scan_session_representation(session)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&scan)?);
            } else {
                render_representation_scan(&scan);
            }
        }
        "record" => {
            let confirm = parsed.confirm.as_deref().ok_or(UsageError::Message(
                "representation record requires --confirm <sha256>".into(),
            ))?;
            let scan = broker.record_session_representation(session, confirm)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&scan)?);
            } else {
                render_representation_scan(&scan);
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown representation action {other:?}; expected scan, status, or record"
            )));
        }
    }
    Ok(())
}

pub(super) fn render_representation_scan(scan: &crate::RepresentationScan) {
    out!(
        "Session {} head {} ({} changed path(s) since {})",
        scan.session_id,
        short(&scan.session_head),
        scan.paths(),
        short(&scan.base)
    );
    if let Some(record) = &scan.existing {
        match record.representing_commit.as_deref() {
            Some(commit) => out!(
                "  recorded: represented by {} on {} ({})",
                short(commit),
                record.representing_ref,
                record.discovery.as_str()
            ),
            None => out!(
                "  recorded: nothing to represent on {} ({})",
                record.representing_ref,
                record.discovery.as_str()
            ),
        }
        return;
    }
    match &scan.search.outcome {
        crate::LandingOutcome::NothingToRepresent => {
            out!(
                "  nothing to represent: this head adds no net change to {}",
                scan.branch
            );
            out!(
                "  next: aethyme broker advanced representation record --session {} --confirm {}",
                scan.session_id,
                scan.digest
            );
        }
        crate::LandingOutcome::Landed(landing) => {
            out!(
                "  landed on {} as {} ({})",
                scan.branch,
                short(&landing.commit),
                landing.subject
            );
            out!(
                "  {} of {} path(s) matched; {} commit(s) examined",
                landing.paths,
                scan.paths(),
                scan.search.examined
            );
            out!(
                "  next: aethyme broker advanced representation record --session {} --confirm {}",
                scan.session_id,
                scan.digest
            );
        }
        crate::LandingOutcome::NotFound { closest } => {
            out!(
                "  NOT represented on {} ({} commit(s) examined{})",
                scan.branch,
                scan.search.examined,
                if scan.search.truncated {
                    ", search truncated"
                } else {
                    ""
                }
            );
            match closest {
                Some(closest) => out!(
                    "  closest was {} ({}): matched {} path(s), missing {}",
                    short(&closest.commit),
                    closest.subject,
                    closest.matched_paths,
                    closest.missing_path
                ),
                None => out!("  no commit on {} carried any of this work", scan.branch),
            }
            out!(
                "  next: aethyme broker submit --session {}",
                scan.session_id
            );
        }
    }
}

pub(super) fn render_submission_plan(plan: &crate::SubmissionPlan, checkout: &crate::GitRepo) {
    out!(
        "Planning session {} — HEAD {} against base {}",
        plan.session_id,
        short_sha(&plan.session_head),
        short_sha(&plan.integration_head)
    );
    out!(
        "  recorded baseline: {}",
        plan.recorded_baseline
            .as_deref()
            .map(short_sha)
            .unwrap_or("missing")
    );

    render_submission_group(
        "session-owned commits",
        plan.commits
            .iter()
            .filter(|commit| commit.ownership == crate::SubmissionCommitOwnership::SessionOwned),
        checkout,
    );
    render_submission_group(
        "inherited baseline history (not replayed)",
        plan.commits.iter().filter(|commit| {
            commit.ownership == crate::SubmissionCommitOwnership::InheritedFromRecordedBaseline
        }),
        checkout,
    );
    render_submission_group(
        "ambiguous commits (submission refused)",
        plan.commits.iter().filter(|commit| {
            commit.ownership == crate::SubmissionCommitOwnership::Ambiguous
                || commit.integration_state == crate::SubmissionIntegrationState::Ambiguous
        }),
        checkout,
    );

    out!(
        "  merged-tree delta: {} file(s)",
        plan.merged_tree_paths.len()
    );
    for path in plan.merged_tree_paths.iter().take(10) {
        out!("    {path}");
    }
    if plan.merged_tree_paths.len() > 10 {
        out!("    ... and {} more", plan.merged_tree_paths.len() - 10);
    }
    for warning in &plan.warnings {
        out!("  warning: {warning}");
    }
}

pub(super) fn render_submission_group<'a>(
    label: &str,
    commits: impl Iterator<Item = &'a crate::SubmissionCommitProvenance>,
    checkout: &crate::GitRepo,
) {
    let commits = commits.collect::<Vec<_>>();
    out!("  {label}: {}", commits.len());
    for commit in commits.iter().take(10) {
        let subject = checkout
            .commit_message(&commit.commit)
            .ok()
            .and_then(|message| message.lines().next().map(str::to_string))
            .unwrap_or_else(|| "<subject unavailable>".into());
        let state = match commit.integration_state {
            crate::SubmissionIntegrationState::Pending => "pending replay",
            crate::SubmissionIntegrationState::AlreadyIntegratedByAncestry => {
                "already integrated by ancestry"
            }
            crate::SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity => {
                "already integrated by patch identity"
            }
            crate::SubmissionIntegrationState::Ambiguous => "ambiguous integration identity",
        };
        out!("    {} {subject} [{state}]", short_sha(&commit.commit));
    }
    if commits.len() > 10 {
        out!("    ... and {} more", commits.len() - 10);
    }
}

/// `broker submit`.
/// Refuse a submission whose tracked cross-process removals carry no contract
/// decision, before any gate starts building (#418).
///
/// Only a refusal is fatal. When the session cannot be inspected, the
/// preflight steps aside with a warning: submit reports that failure in its
/// own terms, and the contract gate on the merged tree stays authoritative.
fn contract_preflight(broker: &mut crate::Broker, session: i64) -> Result<(), UsageError> {
    let inspected = (|| -> Result<Result<(), String>, String> {
        let info = broker
            .store()
            .session(session)
            .map_err(|error| format!("cannot load session {session}: {error}"))?;
        let repo_root = std::path::PathBuf::from(&info.worktree_path);
        crate::contract_check::preflight_submit_decision_with(&repo_root, || {
            let _span = crate::phase_telemetry::span("submit_contract_planning");
            let checkout = crate::GitRepo::discover(&repo_root)
                .map_err(|error| format!("cannot inspect the session worktree: {error}"))?;
            let plan = broker
                .submission_plan(session)
                .map_err(|error| format!("cannot plan the submission: {error}"))?;
            let base = checkout
                .merge_base("HEAD", &plan.integration_head)
                .map_err(|error| format!("cannot find the submission base: {error}"))?;
            let messages = plan
                .pending_owned_commit_ids()
                .iter()
                .map(|commit| checkout.commit_message(commit))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| format!("cannot read the pending commit messages: {error}"))?
                .join("\n");
            Ok((base, messages))
        })
    })();
    match inspected {
        Ok(verdict) => verdict.map_err(UsageError::Message),
        Err(reason) => {
            eprintln!(
                "warning: skipped the contract-decision preflight ({reason}); \
                 the contract gate still checks the merged tree."
            );
            Ok(())
        }
    }
}

/// `[review.file_rules]` before any gate runs: a measured blocking finding
/// refuses the submission; warnings, an invalid table and a change that could
/// not be measured are printed and never refuse.
fn file_rules_preflight(
    broker: &crate::Broker,
    session: i64,
    json: bool,
) -> Result<Option<crate::FileRuleReport>, UsageError> {
    let report = match broker.session_file_rules(session) {
        Ok(report) => report,
        Err(reason) => {
            eprintln!("warning: skipped the [review.file_rules] check ({reason}).");
            return Ok(None);
        }
    };
    let Some(report) = report else {
        return Ok(None);
    };
    if report.blocked {
        if json {
            out!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "submitted": false,
                    "file_rules": report,
                }))?
            );
        }
        return Err(UsageError::Exit {
            message: format!("{}\nNothing was submitted.", report.refusal_message()),
            code: crate::exit_status::REFUSED,
        });
    }
    if !json {
        for line in report.warning_lines() {
            out!("Warning: {line}");
        }
    }
    Ok(Some(report))
}

pub(super) fn run_submit_batch(
    parsed: Parsed,
    request: crate::merge::BatchRequest,
) -> Result<(), UsageError> {
    let id = parsed.session.ok_or_else(|| {
        UsageError::Message("submit batch requires a coordinator --session <id>".into())
    })?;
    if parsed.read_only_snapshot {
        return Err(super::read_only_refusal(
            &parsed,
            "broker submit batch",
            "run it from a live coordinator session",
        ));
    }
    crate::agent_hook::knowledge::refusal::checking(id);
    let result = open_broker(false)?.verify_batch(
        id,
        request,
        if parsed.no_cache {
            crate::CachePolicy::Bypass
        } else {
            crate::CachePolicy::Use
        },
    )?;
    crate::phase_telemetry::attach("batch_verification", result.metric_details());
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        out!("Batch verification {}", result.state);
        if result.state == "verified" {
            out!("{}", serde_json::to_string_pretty(&result)?);
        }
    }
    if result.state == "verified" {
        Ok(())
    } else {
        Err(UsageError::Exit {
            message: format!("batch verification {}", result.state),
            code: crate::exit_status::REFUSED,
        })
    }
}

pub(super) fn run_submit(parsed: Parsed, coordinator: Option<i64>) -> Result<(), UsageError> {
    let session = parsed
        .session
        .ok_or(UsageError::Message("submit requires --session <id>".into()))?;
    crate::agent_hook::knowledge::refusal::checking(session);
    let open_started = std::time::Instant::now();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let open_ms = open_started.elapsed().as_millis() as u64;
    let preflight_started = std::time::Instant::now();
    let preflight = contract_preflight(&mut broker, session);
    let preflight_ms = preflight_started.elapsed().as_millis() as u64;
    telemetry::set_command_metric_details(serde_json::json!({"phase_timings_ms": {
        "broker_open": open_ms, "contract_preflight": preflight_ms,
    }}));
    preflight?;
    let file_rules_started = std::time::Instant::now();
    let file_rules = file_rules_preflight(&broker, session, parsed.json)?;
    let file_rules_ms = file_rules_started.elapsed().as_millis() as u64;
    // A stale session branch is caught up with the default branch before it
    // is verified. Only a conflict refuses; see `session_freshen`.
    // One catch-up at a time per session, held through the submission.
    let freshen_lock = if parsed.read_only_snapshot {
        None
    } else {
        broker.session_freshen_lock(session)
    };
    let freshened = if parsed.read_only_snapshot {
        None
    } else if freshen_lock.is_none() {
        // Another push, submit or sync is catching this session up: do not
        // race it; submit proceeds without freshening.
        Some(crate::FreshenReport::not_run(
            crate::session_freshen::FreshenStage::Submit,
            "locked",
        ))
    } else {
        let outcome =
            broker.freshen_session_branch(session, crate::session_freshen::FreshenStage::Submit);
        if let Some(reason) = outcome.refusal {
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "submitted": false,
                        "freshened": outcome.report,
                    }))?
                );
            }
            return Err(UsageError::Exit {
                message: reason,
                code: crate::exit_status::REFUSED,
            });
        }
        if !parsed.json
            && let Some(notice) = &outcome.report.notice
        {
            out!("{notice}");
        }
        Some(outcome.report)
    };
    // Preflight (dogfood feedback 2026-07-14): show exactly what
    // will be submitted before anything runs — and warn about
    // uncommitted work, which never integrates.
    if !parsed.json
        && let Ok(info) = broker.store().session(session)
        && let Ok(checkout) = crate::GitRepo::discover(std::path::Path::new(&info.worktree_path))
    {
        let plan = broker.submission_plan(session)?;
        render_submission_plan(&plan, &checkout);
        if let Ok(uncommitted) = checkout.uncommitted_summary()
            && !uncommitted.is_empty()
        {
            out!(
                "  ⚠ uncommitted changes NOT included (only committed work integrates): {}",
                uncommitted.describe(5)
            );
        }
    }
    // Opt-in collaboration capture (#660). Off unless `[collaboration]`
    // asks for it, and then this is exactly the legacy submit.
    // Discard timings from any earlier submit in this process.
    drop(crate::submit_progress::take_phase_timings());
    let submit_started = std::time::Instant::now();
    let cache = if parsed.no_cache {
        crate::CachePolicy::Bypass
    } else {
        crate::CachePolicy::Use
    };
    let submitted = match coordinator {
        Some(coordinator) => {
            crate::collaboration_submit::submit_queued(&mut broker, session, cache, coordinator)
        }
        None => crate::collaboration_submit::submit(&mut broker, session, cache),
    };
    let mut phases = crate::submit_progress::take_phase_timings().unwrap_or_default();
    phases.insert("broker_open".into(), open_ms);
    phases.insert("contract_preflight".into(), preflight_ms);
    phases.insert("file_rules_preflight".into(), file_rules_ms);
    phases.insert(
        "submission_total".into(),
        submit_started.elapsed().as_millis() as u64,
    );
    telemetry::set_command_metric_details(serde_json::json!({"phase_timings_ms": phases}));
    let (outcome, capture) = match submitted? {
        crate::collaboration_submit::CaptureSubmit::Submitted { outcome, capture } => {
            (*outcome, capture)
        }
        crate::collaboration_submit::CaptureSubmit::Refused(report) => {
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "submitted": false,
                        "collaboration_capture": report,
                    }))?
                );
            } else {
                eprintln!("✗ {}", report.summary());
            }
            return Err(UsageError::Exit {
                message: "required collaboration capture was not acknowledged; nothing was \
                          submitted"
                    .into(),
                code: crate::exit_status::REFUSED,
            });
        }
        crate::collaboration_submit::CaptureSubmit::HeadMoved { report, error } => {
            // The acknowledged capture retains a commit that was not
            // submitted; it is harmless and answers again if that commit is
            // ever submitted.
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "submitted": false,
                        "error": {
                            "code": "captured_head_moved",
                            "message": error.to_string(),
                        },
                        "collaboration_capture": report,
                    }))?
                );
            } else {
                out!("{}", report.summary());
            }
            return Err(UsageError::Exit {
                message: error.to_string(),
                code: crate::exit_status::for_broker_error(&error),
            });
        }
    };
    crate::agent_hook::knowledge::refusal::failed(&outcome.gate_outcomes);
    if let Some(batch) = &outcome.queued_batch {
        if parsed.json {
            out!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "freshened": freshened,
                    "queued_batch": batch,
                    "landed": false,
                    "next_action": if session == batch.coordinator {
                        "Use the authorized group merge workflow for this exact candidate"
                    } else {
                        "Wait for the named coordinator to handle the exact group candidate"
                    },
                    "collaboration_capture": capture.map(|capture| capture.finish(&broker)),
                }))?
            );
        } else {
            out!(
                "Verified the queued group as one candidate {}.",
                batch.candidate
            );
            out!(
                "  verifier session {}, delivery coordinator session {}",
                batch.verifier,
                batch.coordinator
            );
            if session == batch.coordinator {
                out!("  next: use the authorized group merge workflow for this exact candidate");
            } else {
                out!("  next: wait for the named coordinator to handle the exact group candidate");
            }
            if let Some(capture) = capture {
                out!("{}", capture.finish(&broker).summary());
            }
        }
        return Ok(());
    }
    if parsed.json {
        match capture {
            None => out!(
                "{}",
                serde_json::to_string_pretty(&WithFreshened {
                    outcome: &outcome,
                    freshened: &freshened,
                    file_rules: &file_rules,
                })?
            ),
            Some(capture) => {
                let report = capture.finish(&broker);
                out!(
                    "{}",
                    serde_json::to_string_pretty(&crate::collaboration_submit::WithCapture {
                        outcome: &WithFreshened {
                            outcome: &outcome,
                            freshened: &freshened,
                            file_rules: &file_rules,
                        },
                        collaboration_capture: &report,
                    })?
                );
            }
        }
        let code = submission_exit_code(&outcome);
        if code != crate::exit_status::SUCCESS {
            return Err(UsageError::SilentExit(code));
        }
        return Ok(());
    }
    // The legacy verdict is printed first; an advisory capture runs after it
    // and only adds a line. Its outcome never replaces the legacy result.
    let legacy = render_submit_text(&mut broker, &outcome);
    if let Some(capture) = capture {
        out!("{}", capture.finish(&broker).summary());
    }
    legacy
}

/// The legacy text rendering of a submit and its exit status.
fn render_submit_text(
    broker: &mut crate::Broker,
    outcome: &crate::SubmitOutcome,
) -> Result<(), UsageError> {
    if !outcome.conflicts.is_empty() {
        eprintln!("✗ conflict — rejected before any gate ran. Conflicting files:");
        for conflict in &outcome.conflict_details {
            eprintln!(
                "  - {} from session commit {} ({})",
                conflict.path,
                conflict.originating_commit,
                conflict.ownership.as_str()
            );
            if !conflict.integration_side_commits.is_empty() {
                eprintln!(
                    "    integration side: {}",
                    conflict.integration_side_commits.join(", ")
                );
            }
        }
        eprintln!(
            "Instructions written to the session worktree at {}",
            crate::ACTION_REQUIRED_RELPATH
        );
        eprintln!(
            "Quick start: git fetch . {base} && git rebase {base}   (then resubmit)",
            base = outcome.entry.base_commit
        );
        return Err(UsageError::Exit {
            message: "submission conflicted".into(),
            code: crate::exit_status::REFUSED,
        });
    } else {
        if let Some(graph) = &outcome.graph_integrity
            && graph.enforced
        {
            out!(
                "graph integrity: {:?} (tree {}, policy {}) — {}",
                graph.status,
                short_commit(&graph.tree_hash),
                short_commit(&graph.policy_digest),
                graph.reason
            );
            if !graph.changed_paths.is_empty() {
                out!("  stale graph paths: {}", graph.changed_paths.join(", "));
            }
            if let Some(advice) = graph.advice() {
                out!("  advice: {advice}");
            }
        }
        let gate_wall_ms: i64 = outcome
            .gate_outcomes
            .iter()
            .filter(|gate| !gate.cached)
            .filter_map(|gate| gate.duration_ms)
            .sum();
        for gate in &outcome.gate_outcomes {
            if gate.cached {
                out!(
                    "gate {:<20} {} (cached, tree {}, saved {})",
                    gate.gate,
                    gate_status_label(gate.status, gate.failure_class),
                    short_commit(&gate.tree_hash),
                    duration_label(gate.duration_ms)
                );
            } else {
                out!(
                    "gate {:<20} {} in {} (tree {})",
                    gate.gate,
                    gate_status_label(gate.status, gate.failure_class),
                    duration_label(gate.duration_ms),
                    short_commit(&gate.tree_hash),
                );
            }
            render_gate_failure_tail(gate);
        }
        match outcome.gate_verification.status {
            crate::SubmissionGateVerificationStatus::NotRun => {}
            crate::SubmissionGateVerificationStatus::NoConfiguration => out!(
                "verification: conflict-only — the base has no .aethyme/gates.toml; 0 gates selected"
            ),
            crate::SubmissionGateVerificationStatus::NoGatesTriggered => out!(
                "verification: no gate matched this diff ({} configured, 0 selected); review triggers with `aethyme broker advanced gates affected --session {}`",
                outcome.gate_verification.configured_gates,
                outcome.entry.session_id
            ),
            crate::SubmissionGateVerificationStatus::Passed => out!(
                "verification: {} selected gate(s) passed ({} executed, {} cached)",
                outcome.gate_verification.selected_gates,
                outcome.gate_verification.executed_gates,
                outcome.gate_verification.cached_gates
            ),
            crate::SubmissionGateVerificationStatus::Failed => out!(
                "verification: {} selected gate(s) did not all pass",
                outcome.gate_verification.selected_gates
            ),
            // Deliberately not phrased as a failure. The gate never judged the
            // change, so the next action is to free the host resource and
            // resubmit -- not to edit code that has not been shown to be wrong.
            crate::SubmissionGateVerificationStatus::Deferred => out!(
                "verification: deferred — a selected gate could not run on this host \
                 (resources, disk, or its first timeout); the change was not judged. Free \
                 the resource, then `aethyme broker submit --session {}` again without \
                 changing code",
                outcome.entry.session_id
            ),
        }
        if !outcome.no_changes {
            out!("gate wall time: {}ms", gate_wall_ms);
        }
        if outcome.entry.status.as_str() == "verified"
            && matches!(
                outcome.gate_verification.status,
                crate::SubmissionGateVerificationStatus::NoConfiguration
                    | crate::SubmissionGateVerificationStatus::NoGatesTriggered
            )
        {
            out!(
                "entry {} → conflict-checked (no gate verification)",
                outcome.entry.id
            );
        } else {
            out!(
                "entry {} → {}",
                outcome.entry.id,
                outcome.entry.status.as_str(),
            );
            // A verified entry never moves anything, and reads as a silent
            // failure without the reason (#290 phase 2.2).
            if let Some(reason) = &outcome.promotion_suppressed {
                out!("  {reason}");
            }
        }
        if let Some(base) = &outcome.verified_against {
            if base.source == crate::VERIFIED_AGAINST_UPSTREAM {
                out!(
                    "  verified against {} at {} (verify-only: integration is not used)",
                    base.reference,
                    short_commit(&base.commit)
                );
            }
            if let Some(reason) = &base.fallback_reason {
                eprintln!("⚠ {reason}");
            }
        }
        for warning in &outcome.lease_warnings {
            eprintln!(
                "note: path overlap ({}): {}",
                crate::lease_wording::merge_conflict_risk(warning.severity.as_deref()),
                crate::lease_wording::session_path_overlap(
                    warning.session_id,
                    &warning.path,
                    warning.reason.as_deref()
                )
            );
            if let Some(changes) = &warning.other_changes {
                eprintln!("{}", crate::overlap_diff::render(changes, "  "));
            }
        }
        if outcome.no_changes {
            // "Nothing pending" is the right summary only when nothing was
            // set aside. Commits that predate the recorded baseline are not
            // session-owned, and saying so here is what saves the reader
            // from reading the plan JSON to find out why (issue #144).
            let inherited = outcome
                .submission_plan
                .commits
                .iter()
                .filter(|commit| {
                    commit.ownership
                        == crate::SubmissionCommitOwnership::InheritedFromRecordedBaseline
                })
                .count();
            if inherited > 0 {
                out!(
                    "What now: no pending session-owned content remains to integrate, but \
                     {inherited} commit(s) on this branch predate the recorded baseline{} \
                     and are not session-owned, so they were not replayed. To submit them, \
                     re-adopt the worktree from a base that precedes them.",
                    outcome
                        .submission_plan
                        .recorded_baseline
                        .as_deref()
                        .map(|baseline| format!(" ({})", &baseline[..12.min(baseline.len())]))
                        .unwrap_or_default(),
                );
            } else {
                out!(
                    "What now: no pending session-owned content remains to integrate; \
                     aethyme/integration was not moved and no gates ran."
                );
            }
            return Ok(());
        }
        if outcome.entry.status.as_str() == "rejected"
            || outcome.gate_verification.status == crate::SubmissionGateVerificationStatus::Deferred
        {
            // "Fix forward" only follows a verdict. A deferred change was never
            // judged, so there is nothing yet to fix.
            if outcome.entry.status.as_str() == "rejected"
                && let Ok(info) = broker.store().session(outcome.entry.session_id)
                && std::path::Path::new(&info.worktree_path) == broker.main_root()
            {
                eprintln!(
                    "note: this work is already on main (main-checkout session) — \
                     the broker cannot hold it back. Fix forward on main and resubmit."
                );
            }
            let code = submission_exit_code(outcome);
            return Err(UsageError::Exit {
                message: if code == crate::exit_status::ENVIRONMENT {
                    "gates could not run on this host (resource contention or \
                     environment); the code was not judged. Free the resource and resubmit"
                        .into()
                } else {
                    "gates failed on the merged tree".into()
                },
                code,
            });
        }
        // "What now?" — the next expected human action was
        // implicit (dogfood feedback 2026-07-14).
        // The same guard finish and blockers use: `push --pr` refuses without
        // a fetched default branch or the repository's push opt-in, so name
        // the step that works there instead.
        let session_id = outcome.entry.session_id;
        let has_default = broker.repo_handle().upstream_default().is_some();
        let land = if has_default && crate::session_push::session_push_enabled(broker.repo_handle())
        {
            format!(
                "Land the work through the session's pull request \
                 (`aethyme broker push --session {session_id} --pr`)"
            )
        } else if has_default {
            format!(
                "Session pushes are not enabled here (commit `push_session_branches = true` \
                 under [delivery] in .aethyme/config.toml to allow them): land the work \
                 through a pull request, then prove it landed (`aethyme broker advanced \
                 representation scan --session {session_id}`)"
            )
        } else {
            format!(
                "With no fetched default branch, land the work by merging the session branch \
                 into the local default branch, then prove it landed (`aethyme broker advanced \
                 representation scan --session {session_id}`)"
            )
        };
        out!(
            "What now: entry {} is verified and nothing moved locally. {land}, or finish \
             with `aethyme broker finish --session {session_id}`.",
            outcome.entry.id,
        );
    }
    // `--json` used to exit 0 for a rejected or conflicted entry, so a
    // caller reading only the exit code saw a failed gate as success.
    let code = submission_exit_code(outcome);
    if code != crate::exit_status::SUCCESS {
        return Err(UsageError::SilentExit(code));
    }
    Ok(())
}

/// `broker repair`.
/// `broker push`: publish the session's own branch, optionally with a draft PR.
/// `broker sync`.
/// The one command to run next when the session's preparation is stale
/// because the idle strip or a restore removed its dependencies.
fn stripped_next_action(broker: &crate::Broker, session: i64) -> Option<String> {
    crate::preparation::stripped_since_prepared(broker.main_root(), session).then(|| {
        crate::phase_telemetry::add("prepare_next_action_shown", std::time::Duration::ZERO);
        crate::preparation::prepare_command(session)
    })
}

/// The one-line next action `push` and `sync` print.
fn prepare_next_line(command: &str) -> String {
    format!(
        "Next: dependencies were removed (idle strip or restore); prepare before building or testing: {command}"
    )
}

/// `outcome` with what freshening did, under `freshened`. Flattened rather
/// than inserted into a JSON value, which would sort the outcome's keys: the
/// legacy fields keep their order and `freshened` follows them.
#[derive(serde::Serialize)]
struct WithFreshened<'a, T: serde::Serialize> {
    #[serde(flatten)]
    outcome: &'a T,
    #[serde(skip_serializing_if = "Option::is_none")]
    freshened: &'a Option<crate::FreshenReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_rules: &'a Option<crate::FileRuleReport>,
}

/// `report` with `preparation_next_action` when there is one.
fn with_prepare_next(mut report: serde_json::Value, next: Option<&str>) -> serde_json::Value {
    if let (Some(next), Some(object)) = (next, report.as_object_mut()) {
        object.insert("preparation_next_action".into(), next.into());
    }
    report
}

pub(super) fn run_sync(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.all {
        if parsed.session.is_some() {
            return Err(UsageError::Message(
                "sync --all cannot be combined with --session".into(),
            ));
        }
        let mut broker = open_broker(parsed.read_only_snapshot)?;
        let sessions = broker
            .store()
            .live_sessions()?
            .into_iter()
            .map(|session| session.id)
            .collect::<Vec<_>>();
        let mut reports = Vec::new();
        let mut failures = Vec::new();
        for session_id in sessions {
            // Skip a session another invocation is catching up right now.
            let _lock = if parsed.read_only_snapshot {
                None
            } else {
                match broker
                    .session_freshen_lock_within(session_id, std::time::Duration::from_millis(500))
                {
                    Some(lock) => Some(lock),
                    None => {
                        failures.push(serde_json::json!({
                            "session_id": session_id,
                            "error": "skipped: another push, submit or sync is catching \
                                      this session up",
                        }));
                        continue;
                    }
                }
            };
            match broker.sync_session_with(session_id, parsed.unstack) {
                Ok(report) => reports.push(report),
                Err(error) => failures.push(serde_json::json!({
                    "session_id": session_id,
                    "error": error.to_string(),
                })),
            }
        }
        if parsed.json {
            out!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "sessions_scanned": reports.len() + failures.len(),
                    "reports": reports,
                    "failures": failures,
                }))?
            );
        } else {
            for report in &reports {
                out!(
                    "session {}: {:?} ({})",
                    report.session_id,
                    report.outcome,
                    report.branch
                );
                for path in &report.conflicts {
                    out!("  conflict: {path}");
                }
            }
            for failure in &failures {
                out!(
                    "session {}: sync failed: {}",
                    failure["session_id"].as_i64().unwrap_or_default(),
                    failure["error"].as_str().unwrap_or("unknown error")
                );
            }
        }
        if !failures.is_empty() {
            return Err(UsageError::SilentExit(crate::exit_status::REFUSED));
        }
        return Ok(());
    }
    let session = parsed.session.ok_or(UsageError::Message(
        "sync requires --session <id> or --all".into(),
    ))?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    // Do not move a branch another push or submit is catching up.
    let freshen_lock = if parsed.read_only_snapshot {
        None
    } else {
        broker.session_freshen_lock(session)
    };
    if !parsed.read_only_snapshot && freshen_lock.is_none() {
        return Err(UsageError::Exit {
            message: format!(
                "session {session} is being caught up by another push, submit or sync; \
                 nothing was changed. Retry when it finishes"
            ),
            code: crate::exit_status::REFUSED,
        });
    }
    let report = broker.sync_session_with(session, parsed.unstack)?;
    let conflict = report.outcome == crate::SyncOutcome::Conflict;
    let prepare_next = stripped_next_action(&broker, session);
    if parsed.json {
        out!(
            "{}",
            serde_json::to_string_pretty(&with_prepare_next(
                serde_json::to_value(&report)?,
                prepare_next.as_deref()
            ))?
        );
    } else {
        if let Some(note) = &report.stack_note {
            out!("Stack: {note}");
        }
        let short = |oid: &str| oid[..oid.len().min(12)].to_string();
        match report.outcome {
            crate::SyncOutcome::AlreadyCurrent => out!(
                "Session {} is current: {} contains {} at {}",
                report.session_id,
                report.branch,
                report.default_ref,
                short(&report.default_commit)
            ),
            crate::SyncOutcome::Synced => {
                // Name the direction and say nothing left this machine: "merged
                // into published branch" read as "my branch is published"
                // (2026-10-03), when only the local session branch moved.
                let (action, remote_state) = match report.strategy {
                    crate::SyncStrategy::Rebase => (
                        format!("rebased {} onto {}", report.branch, report.default_ref),
                        "the branch is not on the remote yet",
                    ),
                    // `None` never accompanies `Synced`.
                    crate::SyncStrategy::Merge | crate::SyncStrategy::None => (
                        format!("merged {} into {}", report.default_ref, report.branch),
                        "the remote branch is unchanged",
                    ),
                };
                out!(
                    "Synced session {} locally: {action}, bringing in {} commit(s): {} -> {}",
                    report.session_id,
                    report.behind_before,
                    short(&report.before),
                    short(&report.after)
                );
                out!("  Nothing was pushed: {remote_state}.");
                if let Some(next) = &report.next_action {
                    out!("  Next: `{next}` to publish it.");
                }
            }
            crate::SyncOutcome::Conflict => {
                eprintln!(
                    "✗ not synced: catching up with {} ({} commit(s) behind) would conflict; \
                     nothing was changed",
                    report.default_ref, report.behind_before
                );
                for path in &report.conflicts {
                    eprintln!("  conflict: {path}");
                }
                eprintln!("  resolve by hand:");
                for command in &report.manual_commands {
                    eprintln!("    {command}");
                }
            }
        }
        if let Some(note) = &report.fetch_note {
            out!("  note: {note}");
        }
        if let Some(next) = &prepare_next {
            out!("{}", prepare_next_line(next));
        }
    }
    if conflict {
        return Err(UsageError::SilentExit(crate::exit_status::REFUSED));
    }
    Ok(())
}

/// `broker push --plan`: what the push would send and how, without pushing.
fn run_push_plan(parsed: &Parsed, session: i64) -> Result<(), UsageError> {
    if parsed.open_pr {
        return Err(UsageError::Message(
            "--plan cannot be combined with --pr; the plan describes the push only".into(),
        ));
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let plan = broker.plan_session_push(session)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    let short = |oid: &Option<String>| {
        oid.as_deref().map_or("none".to_string(), |oid| {
            oid[..oid.len().min(12)].to_string()
        })
    };
    out!(
        "Push plan for session {} (nothing pushed): {} -> {} {}",
        plan.session_id,
        short(&plan.proposed_sha),
        if plan.remote.is_empty() {
            "?"
        } else {
            plan.remote.as_str()
        },
        plan.destination_ref
    );
    out!(
        "  remote branch last known: {} (recorded {}, tracking {})",
        short(&plan.remote_sha_last_known),
        short(&plan.remote_sha_recorded),
        short(&plan.remote_sha_tracking)
    );
    match (&plan.remote_read_error, plan.remote_observed) {
        (Some(error), _) => out!("  remote branch now: unreadable ({error})"),
        (None, true) => out!("  remote branch now: {}", short(&plan.remote_sha_observed)),
        (None, false) => out!("  remote branch now: not read"),
    }
    if let Some(count) = plan.commits_to_push {
        out!("  commits not on any remote: {count}");
    }
    match plan.mode {
        "lease" => out!(
            "  mode: lease (replaces {} only if the remote still holds it)",
            short(&plan.lease_expected_sha)
        ),
        "would_refuse" => out!(
            "  mode: would refuse: {}",
            plan.refusal.as_deref().unwrap_or("unknown reason")
        ),
        mode => out!("  mode: {}", mode.replace('_', "-")),
    }
    if plan.mode != "would_refuse" && plan.mode != "up_to_date" {
        out!("  run: {}", plan.command);
    }
    Ok(())
}

pub(super) fn run_push(parsed: Parsed) -> Result<(), UsageError> {
    let session = parsed
        .session
        .ok_or(UsageError::Message("push requires --session <id>".into()))?;
    if parsed.push_plan {
        return run_push_plan(&parsed, session);
    }
    let open_started = std::time::Instant::now();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let open_ms = open_started.elapsed().as_millis() as u64;
    let push_started = std::time::Instant::now();
    let mut report =
        match broker.push_session_with(session, parsed.open_pr, !parsed.read_only_snapshot) {
            Ok(report) => report,
            Err(crate::BrokerOpError::CoordinatedOperationBlocked { recovery, .. }) => {
                return Err(UsageError::Exit {
                    message: recovery.to_string(),
                    code: crate::exit_status::OUTCOME_UNKNOWN,
                });
            }
            Err(crate::BrokerOpError::InvalidCoordinatedOperation { reason }) => {
                return Err(crate::BrokerOpError::InvalidCoordinatedOperation {
                    reason: crate::session_push::with_pre_push_path_hint(&reason),
                }
                .into());
            }
            Err(error) => {
                // A conflict refusal from freshening is printed like submit's:
                // one JSON object carrying `freshened`.
                if parsed.json
                    && let Some(freshened) = crate::session_freshen::take_refusal_report()
                {
                    out!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "pushed": false,
                            "freshened": freshened,
                            "error": error.to_string(),
                        }))?
                    );
                    super::telemetry::set_outcome_reason(
                        crate::exit_status::reason_for_broker_error(&error),
                    );
                    return Err(UsageError::SilentExit(
                        crate::exit_status::for_broker_error(&error),
                    ));
                }
                return Err(error.into());
            }
        };
    let push_ms = push_started.elapsed().as_millis() as u64;
    let review_started = std::time::Instant::now();
    report.review_run = review_on_push(broker.main_root(), &report);
    let review_ms = review_started.elapsed().as_millis() as u64;
    let proof_started = std::time::Instant::now();
    report.proof_run = Some(crate::proof_lane::on_push(
        broker.main_root(),
        report.session_id,
        &report.pushed_oid,
    ));
    let proof_ms = proof_started.elapsed().as_millis() as u64;
    let related_started = std::time::Instant::now();
    let related = crate::push_related::for_push(broker.main_root(), &report.pushed_oid);
    let related_ms = related_started.elapsed().as_millis() as u64;
    let mut phases = report.phase_timings_ms.clone();
    phases.insert("related".into(), related_ms);
    phases.insert("broker_open".into(), open_ms);
    phases.insert("push_session".into(), push_ms);
    phases.insert("review_on_push".into(), review_ms);
    phases.insert("proof_on_push".into(), proof_ms);
    telemetry::set_command_metric_details(serde_json::json!({"phase_timings_ms": phases}));
    let prepare_next = stripped_next_action(&broker, session);
    if parsed.json {
        let mut value = with_prepare_next(serde_json::to_value(&report)?, prepare_next.as_deref());
        if let (Some(block), Some(object)) = (&related, value.as_object_mut()) {
            object.insert("related".into(), block.json.clone());
        }
        out!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }
    if let Some(next) = &prepare_next {
        out!("{}", prepare_next_line(next));
    }
    if let Some(notice) = report.freshened.as_ref().and_then(|f| f.notice.as_ref()) {
        out!("{notice}");
    }
    let previous = report
        .previous_remote_oid
        .as_deref()
        .map_or("new branch".to_string(), |oid| {
            format!("was {}", &oid[..oid.len().min(12)])
        });
    out!(
        "Pushed {} to {}/{} at {} ({previous}; {} commit(s) not on the remote before)",
        report.branch,
        report.remote,
        report.branch,
        &report.pushed_oid[..report.pushed_oid.len().min(12)],
        report.commits_pushed
    );
    if report.uncommitted_files > 0 {
        let counts = &report.uncommitted;
        let mut parts = Vec::new();
        if counts.modified > 0 {
            parts.push(format!("{} modified", counts.modified));
        }
        if counts.untracked_entries > 0 {
            parts.push(format!("{} untracked", counts.untracked_entries));
        }
        let more = report
            .uncommitted_files
            .saturating_sub(u32::try_from(counts.sample.len()).unwrap_or(u32::MAX));
        let more = if more > 0 {
            format!(", +{more} more")
        } else {
            String::new()
        };
        out!(
            "  Not pushed: {} ({}{more}); commit them and push again",
            parts.join(", "),
            counts.sample.join(", ")
        );
    }
    if let Some(drift) = report
        .default_branch
        .as_ref()
        .filter(|drift| drift.behind > 0)
    {
        if drift.would_conflict {
            out!(
                "  Warning: {} moved {} commit(s) past this branch, and merging it would \
                 conflict in: {}",
                drift.reference,
                drift.behind,
                drift.conflicting_paths.join(", ")
            );
        } else {
            out!(
                "  {} moved {} commit(s) past this branch; it still merges cleanly",
                drift.reference,
                drift.behind
            );
        }
        if drift.sync_impact == crate::main_drift::SyncImpact::Disjoint {
            out!(
                "  Graph impact is disjoint; intermediate sync may be deferred. Validate the current merge candidate before merging."
            );
        } else if !drift.would_conflict {
            out!("  Graph impact is not proven disjoint; sync before continuing.");
        }
        if let Some(command) = &drift.suggested_command {
            out!("  Catch up with: {command}");
        }
    }
    if let Some(id) = report.pr_watch_id {
        out!("  PR watch #{id} is associated with this session");
    }
    if let Some(note) = &report.pr_watch_note {
        out!("  Warning: {note}");
    }
    if let Some(note) = &report.default_branch_note {
        out!("  Note: {note}");
    }
    if let Some(age) = report.default_branch_fetch_age_seconds
        && !report.default_branch_fetch_skipped_unmoved
    {
        out!(
            "  Note: compared with the default branch as fetched {age}s ago by an earlier \
             broker command; set {}=off to always fetch",
            crate::session_push::PUSH_FETCH_REUSE_ENV
        );
    }
    for overlap in &report.pr_overlaps {
        out!(
            "  {} open PR #{} {}: {}",
            if overlap.conflicting_hunks {
                "Warning: changes the same lines as"
            } else {
                "Touches the same files as"
            },
            overlap.pr,
            overlap.url,
            overlap.files.join(", ")
        );
    }
    for duplicate in &report.duplicate_work {
        out!(
            "  Warning: session {} ({}) also works on {}: {}",
            duplicate.session_id,
            duplicate.status.as_str(),
            match (duplicate.reason, duplicate.pull_request) {
                (crate::DuplicateWorkReason::SameBranch, _) => "the same branch".to_string(),
                (crate::DuplicateWorkReason::TaskMentionsPath, _) =>
                    "a file path named in both tasks".to_string(),
                (crate::DuplicateWorkReason::SameTask, _) => "the same normalized task".to_string(),
                (_, Some(pr)) => format!("PR #{pr}"),
                (_, None) => "the same pull request".to_string(),
            },
            duplicate.task.as_deref().unwrap_or("(no task)")
        );
    }
    if !report.pr_overlaps_unknown.is_empty() {
        out!(
            "  Overlap unknown for {} open PR(s) whose change could not be read",
            report.pr_overlaps_unknown.len()
        );
    }
    if report.pr_overlap_listing_unavailable {
        out!(
            "  Warning: open-PR overlap check unavailable; the listing could not be read completely"
        );
    }
    for line in related.iter().flat_map(|block| &block.lines) {
        out!("{line}");
    }
    match &report.pr {
        Some(pr) if pr.created => {
            out!(
                "  Opened {} pull request #{} {}",
                if pr.draft { "draft" } else { "ready" },
                pr.number,
                pr.url
            );
            if pr.draft && pr.ci_skips_drafts {
                out!(
                    "  Note: this repository's CI skips draft pull requests; checks run once \
                     it is marked ready (`gh pr ready {}`, through `aethyme broker advanced gh`)",
                    pr.number
                );
            }
        }
        Some(pr) => out!(
            "  Pull request #{} {} ({}, {})",
            pr.number,
            pr.url,
            pr.state,
            if pr.draft { "draft" } else { "ready" }
        ),
        None => out!(
            "  Open a pull request with: aethyme broker push --session {} --pr",
            report.session_id
        ),
    }
    if let Some(size) = &report.pr_size
        && size.over_threshold
        && size.level == crate::PrSizeLevel::Warning
    {
        out!(
            "  Warning: this change is large after review-policy exclusions ({} files, {} changed lines; [review] pr_size is {} \
             files, {} lines). Consider splitting it; the push was not refused.",
            size.files,
            size.changed_lines,
            size.max_files,
            size.max_changed_lines
        );
    }
    if let Some(boundary) = &report.boundary
        && boundary.is_reportable()
        && boundary.level == crate::BoundaryLevel::Warning
    {
        out!(
            "  Warning: {} The push was not refused; split it by group, or exempt it with a \
             `Boundary-Exempt: <reason>` trailer.",
            boundary.summary_line().replace("**", "")
        );
    }
    if let Some(boundary) = &report.boundary
        && boundary.level == crate::BoundaryLevel::Error
        && boundary.status == crate::BoundaryStatus::Crossed
    {
        out!(
            "  Boundary crossing exempted ({}): {}",
            boundary.groups_touched.join(", "),
            boundary
                .exemptions
                .iter()
                .map(|e| format!(
                    "{} `{}`",
                    crate::boundaries::printable(&e.source),
                    crate::boundaries::printable(&e.detail)
                ))
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
    if let Some(imports) = &report.boundary_imports
        && imports.is_reportable()
    {
        match imports.status {
            crate::ImportCheckStatus::Violations | crate::ImportCheckStatus::Unknown
                if imports.level == crate::BoundaryLevel::Warning =>
            {
                out!(
                    "  Warning: {} The push was not refused; invert the dependency, move the \
                     shared code to a `shared` path, or exempt it with a `Boundary-Exempt: \
                     <reason>` trailer.",
                    imports.summary_line()
                );
            }
            crate::ImportCheckStatus::Violations | crate::ImportCheckStatus::Unknown => {
                out!("  Forbidden imports exempted: {}", imports.summary_line());
            }
            _ => out!("  Note: {}", imports.summary_line()),
        }
    }
    for line in report
        .file_rules
        .iter()
        .flat_map(crate::FileRuleReport::warning_lines)
    {
        out!("  Warning: {line}");
    }
    if let Some(size) = &report.pr_size
        && let Some(diff) = &size.diff_totals
        && !size.excluded.is_empty()
    {
        out!(
            "  Full diff: {} files, {} changed lines; review policy excludes {} file(s) from its PR-size count.",
            diff.files,
            diff.changed_lines,
            size.excluded.len()
        );
    }
    if let Some(run) = &report.review_run
        && run["performed"].as_bool() == Some(true)
    {
        let actions = run["actions"].as_array().map_or(0, Vec::len);
        out!(
            "  Review run on push: {actions} GitHub action(s) for pull request #{}",
            run["pull_request"]
        );
    }
    Ok(())
}

/// `[review] run_on_push`: run one review for the pushed pull request.
///
/// The review is the same `broker advanced review run --from-provider` a tick
/// performs, started as its own process so a slow provider cannot hold the
/// push: past `run_on_push_budget_secs` the push returns and the run carries
/// on in the background, logging to `.aethyme/logs/`. It is never killed,
/// because a coordinated write cut in half would leave an outcome nobody can
/// vouch for. Failure is reported, never fatal: the push already happened.
pub(super) fn review_on_push(
    main_root: &std::path::Path,
    report: &crate::SessionPushReport,
) -> Option<serde_json::Value> {
    let program = std::env::var_os("AETHYME_BIN")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok());
    review_on_push_with(program, main_root, report)
}

fn review_on_push_with(
    program: Option<std::path::PathBuf>,
    main_root: &std::path::Path,
    report: &crate::SessionPushReport,
) -> Option<serde_json::Value> {
    // Where the time goes: `_policy` reading `[review]`, `_child_start`
    // starting the review process, `_child_wait` the run itself, whose own
    // metric row (`review run`) splits it into `review_run_*` phases.
    let loaded = {
        let _span = crate::phase_telemetry::span("review_on_push_policy");
        crate::ReviewPolicy::load(main_root)
    };
    let policy = match loaded {
        Ok(policy) if policy.run_on_push => policy,
        Ok(_) => return None,
        Err(error) => {
            return Some(review_on_push_failure(
                report,
                None,
                &format!("cannot read [review]: {error}"),
            ));
        }
    };
    let Some(pr) = &report.pr else {
        return Some(serde_json::json!({
            "performed": false,
            "skipped": "no open pull request for this branch",
        }));
    };
    if pr.draft {
        return Some(serde_json::json!({
            "performed": false,
            "pull_request": pr.number,
            "skipped": "the pull request is a draft",
        }));
    }
    let Some(program) = program else {
        return Some(review_on_push_failure(
            report,
            Some(pr.number),
            "cannot locate the aethyme executable",
        ));
    };
    let logs = main_root.join(".aethyme/logs");
    let log_path = logs.join(format!("review-on-push-pr{}.log", pr.number));
    let log = std::fs::create_dir_all(&logs)
        .and_then(|()| std::fs::File::create(&log_path))
        .and_then(|file| Ok((file.try_clone()?, file)));
    let Ok((stdout, stderr)) = log else {
        return Some(review_on_push_failure(
            report,
            Some(pr.number),
            &format!("cannot write {}", log_path.display()),
        ));
    };
    let child = {
        let _span = crate::phase_telemetry::span("review_on_push_child_start");
        std::process::Command::new(&program)
            .args(review_run_args(report, pr.number))
            .current_dir(main_root)
            .stdin(std::process::Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
    };
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            return Some(review_on_push_failure(
                report,
                Some(pr.number),
                &format!("cannot start the review run: {error}"),
            ));
        }
    };
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(policy.run_on_push_budget_secs);
    let waiting = crate::phase_telemetry::span("review_on_push_child_wait");
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Ok(None) => break None,
            Err(error) => {
                return Some(review_on_push_failure(
                    report,
                    Some(pr.number),
                    &format!("cannot wait for the review run: {error}"),
                ));
            }
        }
    };
    drop(waiting);
    let output = std::fs::read_to_string(&log_path).unwrap_or_default();
    match status {
        None => Some(review_on_push_failure(
            report,
            Some(pr.number),
            &format!(
                "the review run is still going after {}s; it continues in the background, \
                 logging to {}",
                policy.run_on_push_budget_secs,
                log_path.display()
            ),
        )),
        Some(status) if status.success() => {
            let run = serde_json::from_str::<serde_json::Value>(&output).unwrap_or_default();
            Some(serde_json::json!({
                "performed": true,
                "pull_request": pr.number,
                "actions": run["performed"].clone(),
                "rule_comments": run["rule_comments"].clone(),
                "decisions": run["decisions"].clone(),
            }))
        }
        Some(status) => {
            let tail: Vec<&str> = output.lines().rev().take(5).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            Some(review_on_push_failure(
                report,
                Some(pr.number),
                &format!("the review run exited with {status}: {}", tail.join(" | ")),
            ))
        }
    }
}

fn review_run_args(report: &crate::SessionPushReport, pull_request: i64) -> Vec<String> {
    vec![
        "broker".into(),
        "advanced".into(),
        "review".into(),
        "run".into(),
        "--session".into(),
        report.session_id.to_string(),
        "--repo".into(),
        report.repository.clone(),
        "--pr".into(),
        pull_request.to_string(),
        "--from-provider".into(),
        "--head".into(),
        report.pushed_oid.clone(),
        "--json".into(),
    ]
}

/// A failed or unfinished review run on push: printed as a warning with the
/// exact command to rerun it, and returned for `push --json`.
fn review_on_push_failure(
    report: &crate::SessionPushReport,
    pull_request: Option<i64>,
    error: &str,
) -> serde_json::Value {
    let rerun = pull_request.map(|pr| {
        let args = review_run_args(report, pr)
            .iter()
            .filter(|arg| *arg != "--json")
            .map(|arg| crate::broker::shell_quote(arg))
            .collect::<Vec<_>>()
            .join(" ");
        format!("aethyme {args}")
    });
    eprintln!(
        "warning: review run on push did not complete: {error}{}",
        rerun
            .as_deref()
            .map(|command| format!(". Rerun: {command}"))
            .unwrap_or_default()
    );
    serde_json::json!({
        "performed": false,
        "pull_request": pull_request,
        "error": error,
        "rerun": rerun,
    })
}

pub(super) fn run_repair(parsed: Parsed) -> Result<(), UsageError> {
    let session = parsed
        .session
        .ok_or(UsageError::Message("repair requires --session <id>".into()))?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let report = broker.repair(session)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_repair_report(&report);
    }
    Ok(())
}

/// `broker checkpoint`.
pub(super) fn run_checkpoint(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or(UsageError::Message(
            "checkpoint requires plan or apply".into(),
        ))?;
    let session = parsed.session.ok_or(UsageError::Message(
        "checkpoint plan/apply requires --session <id>".into(),
    ))?;
    // Refuse a malformed command before the writable open below, whose
    // startup maintenance a refused command must not trigger.
    match action {
        "plan" => {}
        "apply" if parsed.confirm.is_none() => {
            return Err(UsageError::Message(
                "checkpoint apply requires --confirm <sha256>".into(),
            ));
        }
        "apply" => {}
        other => {
            return Err(UsageError::Message(format!(
                "unknown checkpoint action {other:?} — expected plan or apply"
            )));
        }
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match action {
        "plan" => {
            let report = broker.plan_session_checkpoint_recovery(session)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Checkpoint recovery for session {}: {}",
                    session,
                    if report.safe { "safe" } else { "refused" }
                );
                out!(
                    "  old: {}",
                    report.old_checkpoint.as_deref().unwrap_or("missing")
                );
                out!(
                    "  proposed: {}",
                    report.proposed_checkpoint.as_deref().unwrap_or("missing")
                );
                out!(
                    "  session HEAD: {} ({}; {} ahead, {} behind)",
                    report.session_head,
                    report
                        .integration_relation
                        .map(|relation| relation.as_str())
                        .unwrap_or("unknown"),
                    report.ahead_commits,
                    report.behind_commits
                );
                out!("  pending commits: {}", report.pending_commits.len());
                out!("  preservation branch: {}", report.preservation_branch);
                for refusal in &report.refusals {
                    out!("  refusal: {refusal}");
                }
                if !report.next_actions.is_empty() {
                    out!("  recovery actions:");
                    for action in &report.next_actions {
                        out!("    {}: {}", action.kind, action.command);
                        out!("      {}", action.description);
                    }
                }
                out!("Plan digest: {}", report.digest);
                if report.safe {
                    out!(
                        "Apply with: aethyme broker advanced checkpoint apply --session {} --confirm {}",
                        session,
                        report.digest
                    );
                }
            }
        }
        "apply" => {
            let confirm = parsed.confirm.as_deref().ok_or(UsageError::Message(
                "checkpoint apply requires --confirm <sha256>".into(),
            ))?;
            let report = broker.apply_session_checkpoint_recovery(session, confirm)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Re-anchored session {} at {} after preserving {}.",
                    session,
                    report.accepted_session_head,
                    report.preservation_ref
                );
                out!("Next: aethyme broker submit --session {session}");
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown checkpoint action {other:?} — expected plan or apply"
            )));
        }
    }
    Ok(())
}

/// `broker queue`.
pub(super) fn run_queue(parsed: Parsed) -> Result<(), UsageError> {
    // Refuse malformed selectors before the writable open below, whose
    // startup maintenance a refused command must not trigger.
    if parsed.positional.first().map(String::as_str) == Some("history") {
        if parsed.positional.len() != 1 {
            return Err(UsageError::Message(
                "queue history accepts no positional arguments".into(),
            ));
        }
    } else if !parsed.positional.is_empty() || parsed.limit.is_some() || parsed.before.is_some() {
        return Err(UsageError::Message(
            "queue accepts no selectors; use `queue history [--limit <n>] [--before <id>]`".into(),
        ));
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    if parsed.positional.first().map(String::as_str) == Some("history") {
        if parsed.positional.len() != 1 {
            return Err(UsageError::Message(
                "queue history accepts no positional arguments".into(),
            ));
        }
        let page = broker
            .store()
            .merge_queue_history_page(parsed.limit.unwrap_or(50), parsed.before)?;
        if parsed.json {
            out!("{}", serde_json::to_string_pretty(&page)?);
        } else {
            render_queue_history(&page);
        }
        return Ok(());
    }
    if !parsed.positional.is_empty() || parsed.limit.is_some() || parsed.before.is_some() {
        return Err(UsageError::Message(
            "queue accepts no selectors; use `queue history [--limit <n>] [--before <id>]`".into(),
        ));
    }
    let mut entries = broker.store().merge_queue()?;
    // Watching a submit in flight is the one polling loop agents run,
    // and the bare inventory grows without bound — it reached 13 KB
    // here, paid on every poll. `--active` answers "is it done yet" in
    // the few entries that can still change. The bare command keeps its
    // documented compatibility-inventory shape.
    if parsed.active {
        entries.retain(|entry| {
            matches!(
                entry.status,
                crate::MergeStatus::Submitted
                    | crate::MergeStatus::Simulating
                    | crate::MergeStatus::Verified
                    | crate::MergeStatus::Conflict
            )
        });
    }
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&entries)?);
    } else if entries.is_empty() {
        out!(
            "{}",
            if parsed.active {
                "No queue entry is in flight."
            } else {
                "Merge queue is empty."
            }
        );
    } else {
        out!("{:<4} {:<4} {:<11} HEAD", "ID", "SID", "STATUS");
        for entry in entries {
            out!(
                "{:<4} {:<4} {:<11} {}",
                entry.id,
                entry.session_id,
                entry.status.as_str(),
                &entry.head_commit[..12.min(entry.head_commit.len())]
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod review_on_push_tests {
    use super::{review_on_push_with, review_run_args};
    use std::os::unix::fs::PermissionsExt;

    fn report(draft: bool) -> crate::SessionPushReport {
        crate::SessionPushReport {
            session_id: 12,
            branch: "agent/x".into(),
            remote: "origin".into(),
            pushed_oid: "a".repeat(40),
            previous_remote_oid: None,
            pre_push_remote_oid: None,
            pre_push_remote_observed: false,
            pushed_refs: Vec::new(),
            commits_pushed: 1,
            uncommitted_files: 0,
            uncommitted: crate::UncommittedCounts::default(),
            pr: Some(crate::SessionPullRequest {
                url: "https://github.com/acme/product/pull/7".into(),
                number: 7,
                state: "OPEN".into(),
                created: false,
                ci_skips_drafts: false,
                draft,
            }),
            pr_overlaps: Vec::new(),
            pr_overlaps_unknown: Vec::new(),
            pr_overlap_listing_unavailable: false,
            duplicate_work: Vec::new(),
            default_branch: None,
            default_branch_note: None,
            default_branch_fetch_age_seconds: None,
            pr_lookup_listing_age_seconds: None,
            default_branch_fetch_skipped_unmoved: false,
            pr_watch_id: None,
            pr_watch_note: None,
            pr_size: None,
            file_rules: None,
            boundary: None,
            boundary_imports: None,
            review_run: None,
            proof_run: None,
            freshened: None,
            phase_timings_ms: Default::default(),
            repository: "acme/product".into(),
        }
    }

    #[test]
    fn push_report_exposes_an_unavailable_overlap_listing() {
        let mut report = report(false);
        report.pr_overlap_listing_unavailable = true;
        let json = serde_json::to_value(report).unwrap();
        assert_eq!(json["pr_overlap_listing_unavailable"], true);
    }

    /// A repository with `[review]` set as given, and a stand-in for
    /// `aethyme` that records its arguments and plays `script`.
    fn fixture(review: &str, script: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();
        std::fs::write(
            root.path().join(".aethyme/config.toml"),
            format!("[review]\n{review}\n"),
        )
        .unwrap();
        let program = root.path().join("aethyme-stub");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\n{script}\n",
                root.path().join("args").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        (root, program)
    }

    #[test]
    fn nothing_runs_unless_run_on_push_is_set() {
        let (root, program) = fixture("schema_version = 1", "exit 0");
        assert_eq!(
            review_on_push_with(Some(program), root.path(), &report(false)),
            None
        );
        assert!(!root.path().join("args").exists());
    }

    #[test]
    fn an_open_pull_request_gets_one_review_run_from_the_provider() {
        let (root, program) = fixture(
            "run_on_push = true",
            r#"printf '{"performed":[{"purpose":"post rule comment"}],"rule_comments":[{"decision":"create"}]}'"#,
        );
        let run = review_on_push_with(Some(program), root.path(), &report(false)).unwrap();
        assert_eq!(run["performed"], true, "{run:#}");
        assert_eq!(run["pull_request"], 7);
        assert_eq!(run["rule_comments"][0]["decision"], "create");
        let args = std::fs::read_to_string(root.path().join("args")).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            review_run_args(&report(false), 7),
            "the idempotent `review run --from-provider` path, for exactly this PR"
        );
    }

    #[test]
    fn a_draft_or_a_missing_pull_request_is_skipped() {
        let (root, program) = fixture("run_on_push = true", "exit 0");
        let run = review_on_push_with(Some(program.clone()), root.path(), &report(true)).unwrap();
        assert_eq!(run["skipped"], "the pull request is a draft");
        let mut none = report(false);
        none.pr = None;
        let run = review_on_push_with(Some(program), root.path(), &none).unwrap();
        assert_eq!(run["performed"], false);
        assert!(!root.path().join("args").exists());
    }

    #[test]
    fn a_failed_review_run_is_reported_with_the_command_to_rerun_it() {
        let (root, program) = fixture("run_on_push = true", "echo 'provider down' >&2\nexit 3");
        let run = review_on_push_with(Some(program), root.path(), &report(false)).unwrap();
        assert_eq!(run["performed"], false, "{run:#}");
        assert!(
            run["error"].as_str().unwrap().contains("provider down"),
            "{run:#}"
        );
        assert_eq!(
            run["rerun"],
            format!(
                "aethyme broker advanced review run --session 12 --repo acme/product --pr 7 --from-provider --head {}",
                "a".repeat(40)
            )
        );
    }

    #[test]
    fn a_slow_review_run_returns_at_the_budget_and_keeps_running() {
        let (root, program) = fixture(
            "run_on_push = true\nrun_on_push_budget_secs = 1",
            "sleep 3\nprintf '{}'",
        );
        let started = std::time::Instant::now();
        let run = review_on_push_with(Some(program), root.path(), &report(false)).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        assert!(
            run["error"]
                .as_str()
                .unwrap()
                .contains("continues in the background"),
            "{run:#}"
        );
    }

    #[test]
    fn an_out_of_range_budget_is_rejected() {
        let (root, program) = fixture("run_on_push = true\nrun_on_push_budget_secs = 0", "exit 0");
        let run = review_on_push_with(Some(program), root.path(), &report(false)).unwrap();
        assert!(
            run["error"]
                .as_str()
                .unwrap()
                .contains("run_on_push_budget_secs"),
            "{run:#}"
        );
    }

    #[test]
    fn an_unknown_review_key_is_rejected() {
        let (root, program) = fixture("run_on_pus = true", "exit 0");
        let run = review_on_push_with(Some(program), root.path(), &report(false)).unwrap();
        assert!(
            run["error"].as_str().unwrap().contains("run_on_pus"),
            "{run:#}"
        );
    }
}

#[cfg(test)]
mod prepare_next_tests {
    use super::*;

    /// `push` and `sync` add the prepare command to their JSON and print it
    /// as one line when the session's dependencies were removed.
    #[test]
    fn the_prepare_next_action_is_added_once_and_named_in_one_line() {
        let command = crate::preparation::prepare_command(7);
        let value = with_prepare_next(serde_json::json!({"session_id": 7}), Some(&command));
        assert_eq!(value["preparation_next_action"], command.as_str());
        let untouched = with_prepare_next(serde_json::json!({"session_id": 7}), None);
        assert!(untouched.get("preparation_next_action").is_none());
        let line = prepare_next_line(&command);
        assert!(line.starts_with("Next: "), "{line}");
        assert!(line.contains(&command), "{line}");
        assert_eq!(line.lines().count(), 1);
    }
}
