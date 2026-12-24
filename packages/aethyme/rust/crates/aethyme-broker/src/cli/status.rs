//! `broker readiness`, `status`, `events`, `metrics`, `doctor`, `init`, `certify` and `scaffold`: reporting on the repository and the broker.

use super::*;

pub(super) fn upstream_relation(local_only: u64, upstream_only: u64) -> String {
    match (local_only, upstream_only) {
        (0, 0) => "fetched upstream matches local main".into(),
        (local, 0) => format!(
            "local main ahead by {local} {}",
            plural(local as usize, "commit", "commits")
        ),
        (0, upstream) => format!(
            "local main behind by {upstream} {}",
            plural(upstream as usize, "commit", "commits")
        ),
        (local, upstream) => format!(
            "diverged: {local} local-only {}, {upstream} upstream-only {}",
            plural(local as usize, "commit", "commits"),
            plural(upstream as usize, "commit", "commits")
        ),
    }
}

pub(super) fn render_readiness_report(
    report: &crate::ReadinessReport,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", crate::render_readiness_json(report)?);
    } else {
        out!("{}", crate::render_readiness_text(report).trim_end());
    }
    Ok(())
}

pub(super) fn render_status_advice(advice: &[crate::StatusAdvice]) {
    out!("Next actions:");
    if advice.is_empty() {
        out!("  none");
        return;
    }
    for (index, item) in advice.iter().enumerate() {
        out!(
            "  {}. {:<7} {}",
            index + 1,
            item.severity.as_str().to_uppercase(),
            item.summary
        );
        if !item.evidence.is_empty() {
            out!("     evidence: {}", item.evidence.join("; "));
        }
        for command in &item.commands {
            out!("     run: {command}");
        }
    }
}

/// `broker readiness`.
pub(super) fn run_readiness(parsed: Parsed) -> Result<(), UsageError> {
    if !parsed.positional.is_empty() {
        return Err(UsageError::Message(
            "readiness does not accept positional arguments".into(),
        ));
    }
    let cwd = std::env::current_dir()
        .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
    let report = crate::inspect_repository_readiness(&cwd);
    render_readiness_report(&report, parsed.json)?;
    if let Some(required) = parsed.required_mode.as_deref() {
        let required =
            crate::RepositoryOperatingMode::parse_requirement(required).ok_or_else(|| {
                UsageError::Message(
                    "--require must be conflict-only, agent-ready, or parallel-ready".into(),
                )
            })?;
        if !report.meets(required) {
            return Err(UsageError::Exit {
                message: format!(
                    "repository mode {} does not meet required {}",
                    report.operating_mode.as_str(),
                    required.as_str()
                ),
                code: 1,
            });
        }
    }
    Ok(())
}

/// Which document `broker status` prints. Telemetry records it so a caller
/// that keeps paying for the full form can be found.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusForm {
    Compact,
    Summary,
    Full,
}

impl StatusForm {
    fn of(parsed: &Parsed) -> Self {
        if parsed.full || parsed.refresh {
            Self::Full
        } else if parsed.summary {
            Self::Summary
        } else {
            Self::Compact
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Summary => "summary",
            Self::Full => "full",
        }
    }
}

/// Attach the status form, `--session` presence, caller hint and section
/// timings to this command's metric row. Every status call writes that row,
/// the compact default included, so a poller can be identified: the row is an
/// append to `.aethyme/logs/command-metrics.jsonl`, never a broker-database
/// write, so the read-only snapshot stays read-only.
fn record_status_metric(
    parsed: &Parsed,
    form: StatusForm,
    phase_timings_ms: &std::collections::BTreeMap<String, u64>,
    evidence_truncated: usize,
) {
    telemetry::set_command_metric_details(serde_json::json!({
        "status_form": form.as_str(),
        "status_json": parsed.json,
        "status_session_flag": parsed.session.is_some(),
        "status_evidence_truncated": evidence_truncated,
        "caller_hint": telemetry::caller_hint(),
        "phase_timings_ms": phase_timings_ms,
    }));
}

fn status_flag_error(parsed: &Parsed, conflict: &str) -> UsageError {
    let mut message = format!("{conflict}.");
    if let Some(id) = parsed.session {
        message = format!(
            "{message} For this session run `aethyme broker status --session {id} --json`."
        );
    } else if !parsed.full {
        message.push_str(" For compact status run `aethyme broker status --json`.");
    }
    if parsed.full {
        message.push_str(" For the whole repository run `aethyme broker status --full --json`.");
    }
    UsageError::Message(message)
}

/// `broker status`.
pub(super) fn run_status(parsed: Parsed) -> Result<(), UsageError> {
    let preflight = crate::phase_telemetry::span("status_preflight_validation");
    // Status reports and never decides, so it may reuse changed-path answers.
    crate::worktree_watch::allow_reuse_for_this_command();
    if parsed.session_view
        && (!parsed.json
            || parsed.session.is_none()
            || parsed.full
            || parsed.summary
            || parsed.refresh)
    {
        return Err(status_flag_error(
            &parsed,
            "--session-view requires --session <id> and --json, and cannot be combined with --full, --summary or --refresh",
        ));
    }
    if parsed.full
        && (parsed.compact
            || parsed.summary
            || parsed.session.is_some()
            || parsed.status_revision.is_some())
    {
        return Err(status_flag_error(
            &parsed,
            "--full cannot be combined with --compact, --summary, --session or --since-revision",
        ));
    }
    if parsed.status_revision.is_some() && (!parsed.json || parsed.summary || parsed.refresh) {
        return Err(status_flag_error(
            &parsed,
            "--since-revision requires JSON compact status and cannot be combined with --summary or --refresh",
        ));
    }
    if parsed.session.is_some() && (parsed.summary || parsed.refresh) {
        return Err(status_flag_error(
            &parsed,
            "--session cannot be combined with --summary or --refresh",
        ));
    }
    if parsed.refresh && parsed.summary {
        return Err(status_flag_error(
            &parsed,
            "--refresh and --summary cannot be combined",
        ));
    }
    if parsed.compact && parsed.summary {
        return Err(status_flag_error(
            &parsed,
            "--compact and --summary cannot be combined",
        ));
    }
    if parsed.compact && parsed.refresh {
        return Err(status_flag_error(
            &parsed,
            "--compact and --refresh cannot be combined",
        ));
    }
    if parsed.refresh && parsed.read_only_snapshot {
        return Err(read_only_refusal(
            &parsed,
            "`--refresh`",
            "run `aethyme broker status` without --refresh",
        ));
    }
    let form = StatusForm::of(&parsed);
    drop(preflight);
    let opened = std::time::Instant::now();
    // Compact is the default for text and JSON alike; only `--full` and
    // `--refresh` build the full `StatusView`.
    let routine = form != StatusForm::Full;
    // Routine status opens a read-only snapshot by design (it must not touch
    // broker storage or mark advisories delivered), and it is the form agents
    // run, so it still checks the scheduled GC service and may start its one
    // background rebind. That child writes the service's own receipt, its
    // command outcome event (through an open that never migrates) and a
    // metrics line; `gc service` surfaces no session advisories and renews
    // or downgrades no task lease. A read-only snapshot that is not merely
    // routine (a compatibility read-only open, when the broker database is
    // newer than this binary) keeps the check strictly read-only: classify,
    // count and advise.
    let gc_service_may_repair = super::gc_service_may_repair(&parsed);
    let broker_open = crate::phase_telemetry::span("status_broker_open");
    let mut broker = if routine {
        let cwd = std::env::current_dir()
            .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
        Broker::open_status_snapshot(&cwd)?
    } else {
        open_broker(parsed.read_only_snapshot)?
    };
    drop(broker_open);
    let open_ms = opened.elapsed().as_millis() as u64;
    let session_id = if form == StatusForm::Compact && parsed.session.is_none() {
        let _span = crate::phase_telemetry::span("status_session_lookup");
        let cwd = std::env::current_dir()
            .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
        let checkout = crate::GitRepo::discover(&cwd)
            .map_err(|error| UsageError::Message(format!("cannot resolve checkout: {error}")))?;
        broker
            .store_ref()
            .session_for_worktree(checkout.root().to_string_lossy().as_ref())?
            .map(|session| session.id)
    } else {
        parsed.session
    };
    if let Some(session_id) = session_id {
        let coordination = {
            let _span = crate::phase_telemetry::span("status_session_coordination");
            crate::agent_hook::session_coordination(&broker, Some(session_id))
        };
        let mut block = {
            let _span = crate::phase_telemetry::span("status_session_block");
            super::status_extras::routine_session_block(&broker, session_id, &coordination)?
        };
        // Where the session's build output and temporary files belong
        // (read-only: status never creates one).
        let scratch_dir = {
            let _span = crate::phase_telemetry::span("status_session_scratch_dir");
            broker.session_scratch_dir(session_id)
        };
        if let Some(object) = block.as_object_mut() {
            object.insert("scratch_dir".into(), serde_json::json!(scratch_dir));
        }
        let lease_requests = crate::phase_telemetry::span("status_session_lease_requests");
        let requests = broker.session_pending_lease_release_requests(session_id)?;
        let count = requests.len();
        let records: Vec<_> = requests.into_iter().take(10)
            .map(|request| serde_json::json!({
                "request_id": request.request_id, "requester_session_id": request.requester_session_id,
                "holder_session_id": request.holder_session_id, "path": request.path
            })).collect();
        drop(lease_requests);
        let peers = {
            let _span = crate::phase_telemetry::span("status_session_peers");
            crate::agent_hook::session_peer_view(&broker, session_id)?
        };
        // The primary checkout's sync state and its advice: the session view
        // is what `status --json` shows from a checkout with a session,
        // including a session adopted on the primary checkout itself.
        let main_checkout_span = crate::phase_telemetry::span("status_main_checkout");
        let main_checkout = crate::main_checkout_sync::load_current_state(
            broker.store_ref(),
            broker.main_root(),
            now_ms(),
        );
        let main_checkout_advice = crate::main_checkout_sync::status_advice(
            broker.store_ref(),
            broker.main_root(),
            now_ms(),
        );
        drop(main_checkout_span);
        // This repository's scheduled GC service: the session view is the
        // status most agents read, so it notices a stale binding as well.
        let gc_service_advice = broker.gc_service_status_advice(false, gc_service_may_repair);
        // Parent, children, recorded PR states and one next action, when the
        // session is part of a stack.
        let stack = {
            let _span = crate::phase_telemetry::span("status_session_stack");
            broker.session_stack_view(session_id)
        };
        let _render = crate::phase_telemetry::span("status_session_render");
        if parsed.json {
            let mut snapshot = serde_json::json!({
                "schema": "aethyme.broker-session-view/v2",
                "session": block,
                "peer_state": peers,
                "global_state": coordination.information,
                "lease_release_requests": {"count": count, "omitted_count": count.saturating_sub(records.len()), "records": records},
                "data_freshness": {"global_warnings": "recorded_partial", "peer_state": "recorded_only", "ownership_claims": "not_inspected", "session_advice": "partial", "deferred_checks_are_unknown": true},
                "drilldown": {"leases": format!("aethyme broker advanced leases --session {session_id} --json"), "recovery": "aethyme broker unblock", "full_status": "aethyme broker status --full --json"}
            });
            if let Some(state) = &main_checkout {
                snapshot["main_checkout"] = serde_json::to_value(state)?;
            }
            if !main_checkout_advice.is_empty() {
                snapshot["main_checkout_advice"] = serde_json::to_value(&main_checkout_advice)?;
            }
            if let Some(advice) = &gc_service_advice {
                snapshot["gc_service_advice"] = serde_json::to_value([advice])?;
            }
            let mut value = super::status_revision::render_session(
                snapshot,
                broker.main_root(),
                Some(session_id),
                parsed.status_revision.as_deref(),
            )?;
            value["form"] = serde_json::json!(form.as_str());
            value["hint"] = serde_json::json!(
                "Use the pre-edit decision and this session's next action. Drill down when you need additional evidence."
            );
            // Outside the revisioned sections: always the current stack.
            if let Some(stack) = &stack {
                value["stack"] = stack.clone();
            }
            out!("{}", serde_json::to_string_pretty(&value)?);
        } else {
            out!(
                "{}",
                super::status_extras::render_routine_session(&block, true)
            );
            if let Some(path) = &scratch_dir {
                out!("Scratch directory: {}", path.display());
            }
            if let Some(line) = crate::agent_hook::render_peer_information(&peers) {
                out!("{line}");
            }
            if count > 0 {
                out!(
                    "Coordination: {count} pending lease release request(s) involving this session (optional heads-ups; no reply needed)."
                );
                for request in records {
                    out!(
                        "  request {} for {} (session {} → session {})",
                        request["request_id"],
                        request["path"],
                        request["requester_session_id"],
                        request["holder_session_id"]
                    );
                }
            }
            if let Some(line) =
                crate::agent_hook::render_repository_information(&coordination.information)
            {
                out!("{line}");
            }
            for advice in &main_checkout_advice {
                out!("Main checkout: {}", advice.summary);
            }
            if let Some(advice) = &gc_service_advice {
                out!("GC service: {}", advice.summary);
            }
            if let Some(action) = stack
                .as_ref()
                .and_then(|stack| stack.get("next_action"))
                .and_then(serde_json::Value::as_str)
            {
                out!("Stack: {action}");
            }
            out!("Details: aethyme broker status --full --json");
        }
        record_status_metric(
            &parsed,
            form,
            &std::collections::BTreeMap::from([
                ("open".into(), open_ms),
                ("command_total".into(), opened.elapsed().as_millis() as u64),
            ]),
            0,
        );
        return Ok(());
    }
    if form == StatusForm::Compact {
        let mut brief = {
            let _span = crate::phase_telemetry::span("status_brief_build");
            if parsed.read_only_snapshot {
                broker.status_brief_snapshot(now_ms())?
            } else {
                broker.status_brief(now_ms())?
            }
        };
        brief
            .advice
            .extend(broker.gc_service_status_advice(true, gc_service_may_repair));
        let context_started = std::time::Instant::now();
        let context = {
            let _span = crate::phase_telemetry::span("status_routine_context");
            broker.routine_status_context(now_ms())?
        };
        let phase_timings_ms = {
            let _span = crate::phase_telemetry::span("status_phase_timing_snapshot");
            brief.phase_timings_ms.insert(
                "context_records".into(),
                context_started.elapsed().as_millis() as u64,
            );
            brief.phase_timings_ms.insert("open".into(), open_ms);
            brief
                .phase_timings_ms
                .insert("command_total".into(), opened.elapsed().as_millis() as u64);
            brief.phase_timings_ms.clone()
        };
        let compact = {
            let _span = crate::phase_telemetry::span("status_compact_projection");
            super::status_compact::CompactStatus::from_brief(brief, context)
        };
        // Outside the revision: who holds the write lock right now is not a
        // repository change a `--since-revision` reader should see.
        let write_lock = {
            let _span = crate::phase_telemetry::span("status_write_lock_snapshot");
            crate::db_busy::long_held_write_lock(broker.store_ref().db_path())
        };
        if parsed.json {
            let _render = crate::phase_telemetry::span("status_compact_render");
            let value = serde_json::to_value(&compact)?;
            let mut value = {
                let _span = crate::phase_telemetry::span("status_revision_render");
                super::status_revision::render(
                    value,
                    broker.main_root(),
                    None,
                    parsed.status_revision.as_deref(),
                )?
            };
            value["form"] = serde_json::json!(StatusForm::Compact.as_str());
            value["hint"] = serde_json::json!(super::status_extras::COMPACT_HINT);
            let stacks = {
                let _span = crate::phase_telemetry::span("status_repository_stack_view");
                broker.repository_stack_view()
            };
            if let Some(stacks) = stacks {
                value["session_stacks"] = stacks;
            }
            let cleanup_advice = {
                let _span = crate::phase_telemetry::span("status_branch_cleanup_advice");
                broker.remote_branch_cleanup_advice()
            };
            if let Some(advice) = cleanup_advice {
                value["remote_branch_cleanup"] = advice;
            }
            if let Some(lock) = &write_lock {
                value["database_write_lock"] = serde_json::to_value(lock)?;
            }
            out!("{}", serde_json::to_string_pretty(&value)?);
        } else {
            let _render = crate::phase_telemetry::span("status_compact_render");
            out!("{}", compact.render_text().trim_end());
            if let Some(lock) = &write_lock {
                out!("{}", lock.message);
            }
            let stacks = {
                let _span = crate::phase_telemetry::span("status_repository_stack_view");
                broker.repository_stack_view()
            };
            if let Some(stacks) = stacks {
                out!(
                    "Stacks: {} stacked session(s), {} needing attention.",
                    stacks["count"],
                    stacks["needs_attention"]
                );
            }
            let cleanup_advice = {
                let _span = crate::phase_telemetry::span("status_branch_cleanup_advice");
                broker.remote_branch_cleanup_advice()
            };
            if let Some(advice) = cleanup_advice {
                out!(
                    "Remote branches: {} merged-session branch(es) await cleanup; {}",
                    advice["backlog"],
                    advice["next_action"].as_str().unwrap_or_default()
                );
            }
        }
        {
            let _span = crate::phase_telemetry::span("status_compact_projection_release");
            drop(compact);
        }
        {
            let _span = crate::phase_telemetry::span("status_write_lock_release");
            drop(write_lock);
        }
        {
            let _span = crate::phase_telemetry::span("status_broker_release");
            drop(broker);
        }
        {
            let _span = crate::phase_telemetry::span("status_metric_detail_record");
            record_status_metric(&parsed, form, &phase_timings_ms, 0);
        }
        {
            let _span = crate::phase_telemetry::span("status_phase_timing_release");
            drop(phase_timings_ms);
        }
        return Ok(());
    }
    // The mandated first step of every session, so its cost is a tax
    // on every agent. `--summary` skips the per-session diff that
    // dominates it and prints only what that step is read for (#182).
    if form == StatusForm::Summary {
        let mut brief = if parsed.read_only_snapshot {
            broker.status_brief_snapshot(now_ms())?
        } else {
            broker.status_brief(now_ms())?
        };
        brief
            .advice
            .extend(broker.gc_service_status_advice(true, gc_service_may_repair));
        brief.phase_timings_ms.insert("open".into(), open_ms);
        brief
            .phase_timings_ms
            .insert("command_total".into(), opened.elapsed().as_millis() as u64);
        let mut evidence_truncated = 0;
        if parsed.json {
            let mut value = serde_json::to_value(&brief)?;
            evidence_truncated = super::status_extras::cap_document_advice_evidence(&mut value);
            out!("{}", serde_json::to_string_pretty(&value)?);
        } else {
            out!("{}", brief.summary.message);
            render_waiters(&brief.waiters);
            render_status_advice(&brief.advice);
        }
        record_status_metric(&parsed, form, &brief.phase_timings_ms, evidence_truncated);
        return Ok(());
    }
    let mut status = if parsed.read_only_snapshot {
        let mut status = broker.status_current_snapshot(now_ms())?;
        status
            .advice
            .extend(broker.gc_service_status_advice(true, gc_service_may_repair));
        status
    } else if parsed.refresh {
        broker.status(now_ms())?
    } else {
        broker.status_current(now_ms())?
    };
    status.phase_timings_ms.insert("open".into(), open_ms);
    status
        .phase_timings_ms
        .insert("command_total".into(), opened.elapsed().as_millis() as u64);
    if parsed.json {
        let mut value = serde_json::to_value(&status)?;
        value["form"] = serde_json::json!(StatusForm::Full.as_str());
        let evidence_truncated = super::status_extras::cap_document_advice_evidence(&mut value);
        out!("{}", serde_json::to_string_pretty(&value)?);
        record_status_metric(&parsed, form, &status.phase_timings_ms, evidence_truncated);
        return Ok(());
    }
    record_status_metric(&parsed, form, &status.phase_timings_ms, 0);
    {
        out!(
            "Integration: {} @ {}",
            status.integration_branch,
            &status.integration_head[..12.min(status.integration_head.len())]
        );
        // Name the ref the lead is counted against. Calling the
        // checkout "main" reported a 382-commit lead over an
        // eleven-day-old feature branch that happened to be checked
        // out, and an agent refused to publish on that number.
        out!(
            "Baseline:    {} @ {}",
            status.publication_baseline_ref,
            short_commit(&status.publication_baseline_head)
        );
        if status.main_head != status.publication_baseline_head {
            out!("Checkout:    {}", short_commit(&status.main_head));
        }
        if let (Some(upstream_ref), Some(upstream_head)) =
            (&status.upstream_ref, &status.upstream_head)
        {
            out!(
                "Upstream:    {} @ {} ({})",
                upstream_ref,
                short_commit(upstream_head),
                upstream_relation(
                    status.main_ahead_upstream_commits,
                    status.main_behind_upstream_commits,
                )
            );
        }
        out!("Summary: {}", status.summary.message);
        if let Some(sweep) = &status.cleanup_retention.last_artifact_sweep {
            let completeness = if sweep.complete {
                "complete"
            } else {
                "incomplete"
            };
            out!(
                "Artifact cache sweep: {} at {} ({completeness}), {} directories, {} entries, {} logical file bytes observed during traversal for later-unlinked entries",
                sweep.scope,
                sweep.at_ms,
                sweep.directories_reclaimed,
                sweep.entries_reclaimed,
                human_bytes(sweep.observed_logical_file_bytes),
            );
            if !sweep.bytes_accounting_complete {
                out!("  artifact-sweep byte accounting is incomplete");
            }
            if sweep.blockers.total > 0 {
                let by_reason = sweep
                    .blockers
                    .by_reason
                    .iter()
                    .map(|(reason, count)| format!("{reason}={count}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                out!(
                    "  artifact-sweep blockers: {} ({by_reason}); {} examples omitted",
                    sweep.blockers.total,
                    sweep.blockers.omitted_examples
                );
                for example in sweep.blockers.examples.iter().take(3) {
                    out!(
                        "    {}{}",
                        example.reason,
                        example
                            .path
                            .as_deref()
                            .map(|path| format!(": {path}"))
                            .unwrap_or_default()
                    );
                }
            }
        } else if let Some(error) = &status.cleanup_retention.last_artifact_sweep_error {
            out!("Artifact cache sweep report unavailable: {error}");
        }
        out!();
        render_status_advice(&status.advice);
        let lease_waiters: Vec<_> = status
            .lease_release_requests
            .iter()
            .filter(|request| request.state == crate::lease_requests::RequestState::Pending)
            .collect();
        if !lease_waiters.is_empty() {
            out!();
            out!(
                "Lease release requests: {} pending (optional heads-ups: nobody waits for a reply and no lease blocks edits)",
                lease_waiters.len()
            );
            for request in lease_waiters.iter().take(10) {
                let waited = now_ms().saturating_sub(request.requested_at).max(0) as u64 / 1_000;
                out!(
                    "  request {}: session {} asked session {} to release {} ({} ago)",
                    request.request_id,
                    request.requester_session_id,
                    request.holder_session_id,
                    request.path,
                    crate::operations::humanize_duration(waited)
                );
            }
            if lease_waiters.len() > 10 {
                out!(
                    "  and {} more pending release requests",
                    lease_waiters.len() - 10
                );
            }
        }
        if !status.outstanding_advisories.is_empty() {
            out!();
            out!(
                "Outstanding advisories: {}",
                status.outstanding_advisories.len()
            );
            for advisory in status.outstanding_advisories.iter().take(10) {
                out!(
                    "  {} [{}]: {}",
                    advisory.id,
                    advisory.severity.as_str(),
                    advisory_text(&advisory.identity),
                );
                out!(
                    "    inspect: aethyme broker advanced advisories show {}",
                    advisory.id
                );
                out!(
                    "    acknowledge: aethyme broker advanced advisories ack {}",
                    advisory.id
                );
            }
            if status.outstanding_advisories.len() > 10 {
                out!(
                    "  and {} more; inspect: aethyme broker advanced advisories list",
                    status.outstanding_advisories.len() - 10
                );
            }
        }
        if let Some(fence) = &status.collaboration_fence {
            out!();
            out!(
                "Collaboration fence: broker.db requires schema {} or newer ({}); binaries \
                 older than that cannot open this repository, and this does not lift if \
                 required capture is turned off",
                fence.min_compatible_schema,
                fence.reason
            );
        }
        if !status.outstanding_entry_exposures.is_empty() {
            out!();
            out!(
                "Publication exposures: {} promoted {} not yet verified on remote main",
                status.outstanding_entry_exposures.len(),
                plural(status.outstanding_entry_exposures.len(), "entry", "entries")
            );
            for exposure in status.outstanding_entry_exposures.iter().take(10) {
                out!(
                    "  qid {} @ {}: {} {}",
                    exposure.queue_entry_id,
                    short_commit(&exposure.promotion_sha),
                    exposure.paths.len(),
                    plural(exposure.paths.len(), "path", "paths")
                );
            }
            if status.outstanding_entry_exposures.len() > 10 {
                out!(
                    "  and {} more",
                    status.outstanding_entry_exposures.len() - 10
                );
            }
            out!("  inspect: aethyme broker advanced exposures plan");
        }
        // A caller parked behind a wedged operation is inside a command
        // that never returns, so it cannot report its own wait. Status
        // is the out-of-band surface that can (issue #147).
        if !status.coordinated_operations.is_empty() {
            out!();
            let holders = status
                .coordinated_operations
                .iter()
                .filter(|operation| operation.holding_lock)
                .count();
            // Only a prepared row is queued for the lock; an `outcome_unknown`
            // row waits on reconciliation, not on the holder.
            let waiters = status
                .coordinated_operations
                .iter()
                .filter(|operation| !operation.holding_lock && operation.status == "prepared")
                .count();
            out!(
                "Coordinated operations: {} unresolved, {} holding a write lock, {} waiting",
                status.coordinated_operations.len(),
                holders,
                waiters
            );
            for operation in status.coordinated_operations.iter().take(10) {
                let role = if operation.holding_lock {
                    "holding".to_string()
                } else {
                    match operation.blocked_by {
                        Some(blocker) => format!("blocked by {blocker}"),
                        None => "queued".to_string(),
                    }
                };
                out!(
                    "  op {:<6} sess {:<4} {:<7} lock {:<28} {:<9} {:>8}  {} :: {}",
                    operation.id,
                    operation.session_id,
                    operation.provider,
                    operation.repository,
                    operation.status,
                    crate::operations::humanize_duration(operation.elapsed_seconds),
                    role,
                    crate::operations::operation_liveness_view_summary(&operation.liveness)
                );
            }
            if status.coordinated_operations.len() > 10 {
                out!("  and {} more", status.coordinated_operations.len() - 10);
            }
            out!("  inspect: aethyme broker advanced operations list");
        }
        out!();
        if status.agents.is_empty() {
            out!("No live sessions.");
        } else {
            out!(
                "{:<4} {:<8} {:<8} {:<30} {:<24} TASK",
                "ID",
                "STATUS",
                "ORIGIN",
                "REPO / TAB / PROVIDER",
                "BRANCH"
            );
            for view in &status.agents {
                let context = view.session.context_label().unwrap_or_else(|| "-".into());
                out!(
                    "{:<4} {:<8} {:<8} {:<30} {:<24} {}",
                    view.session.id,
                    view.derived_status.as_str(),
                    view.session.origin.as_str(),
                    context,
                    view.session.branch,
                    view.session.task.as_deref().unwrap_or("-"),
                );
            }
        }
        let explicit_leases = status
            .leases
            .iter()
            .filter(|lease| lease.kind == crate::LeaseKind::Explicit)
            .collect::<Vec<_>>();
        if !explicit_leases.is_empty() {
            out!();
            out!("Planned explicit leases:");
            for lease in explicit_leases {
                out!("  session {}: {}", lease.session_id, lease.path);
            }
        }
        let current_queue = status
            .queue
            .iter()
            .filter(|entry| queue_status_is_current(entry.status))
            .collect::<Vec<_>>();
        if !current_queue.is_empty() {
            out!();
            out!("Current merge queue:");
            out!("{:<4} {:<4} {:<11} HEAD", "QID", "SID", "QSTATUS");
            for entry in current_queue {
                out!(
                    "{:<4} {:<4} {:<11} {}",
                    entry.id,
                    entry.session_id,
                    entry.status.as_str(),
                    &entry.head_commit[..12.min(entry.head_commit.len())]
                );
            }
        }
        if !status.in_flight_submits.is_empty() {
            out!();
            out!("Submits in progress:");
            for submit in &status.in_flight_submits {
                let mut line = format!(
                    "  session {}: {} for {} (total {}",
                    submit.session_id,
                    submit.phase,
                    crate::submit_progress::duration_label(submit.phase_elapsed_ms),
                    crate::submit_progress::duration_label(submit.elapsed_ms)
                );
                line.push_str(&format!(
                    ", last progress {} ago)",
                    crate::submit_progress::duration_label(submit.last_progress_age_ms)
                ));
                if !submit.alive {
                    line.push_str(" -- process gone");
                } else if submit.possibly_stalled {
                    line.push_str(" -- possibly stalled");
                }
                out!("{line}");
                if let Some(position) = &submit.position {
                    out!(
                        "    {}",
                        crate::submit_progress::describe_position(position)
                    );
                }
                if !submit.last_progress.is_empty() {
                    out!("    last: {}", submit.last_progress);
                }
            }
        }
        render_waiters(&status.waiters);
        let terminal_counts = &status.queue_history.terminal_counts;
        if !terminal_counts.is_empty() {
            let total = terminal_counts.iter().map(|item| item.count).sum::<usize>();
            let summary = terminal_counts
                .iter()
                .map(|item| format!("{} {}", item.status.as_str(), item.count))
                .collect::<Vec<_>>()
                .join(", ");
            out!();
            out!(
                "Queue history: {total} terminal {} ({summary}).",
                plural(total, "entry", "entries")
            );
            out!("  inspect: {}", status.queue_history.command);
        }
        if status.advisory_delivery.shown_advisories > 0 {
            out!();
            out!(
                "Advisory delivery: {} shown, {} actioned, {} displays.",
                status.advisory_delivery.shown_advisories,
                status.advisory_delivery.actioned_advisories,
                status.advisory_delivery.total_shows,
            );
            out!("  inspect: aethyme broker advanced advisories metrics");
        }
        print_overlap_warnings(&status.overlap_pairs);
        print_promoted_conflict_warnings(&status.promoted_conflicts);
    }
    Ok(())
}

/// `broker events`.
pub(super) fn run_events(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.first().map(String::as_str) == Some("prune") {
        let keep_days = parsed.keep_days.ok_or(UsageError::Message(
            "events prune requires --keep-days <n>".into(),
        ))?;
        let mut broker = open_broker(parsed.read_only_snapshot)?;
        let cutoff = now_ms() - keep_days * 24 * 60 * 60 * 1000;
        let removed = broker.store().prune_events_before(cutoff)?;
        if parsed.json {
            out!("{{\"pruned\":{removed}}}");
        } else {
            out!("Pruned {removed} event(s) older than {keep_days} day(s).");
        }
        return Ok(());
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    if let Some(session_id) = parsed.session {
        broker.store_ref().session(session_id)?;
    }
    let mut cursor = parsed.since.unwrap_or(0);
    // Register before reading so a commit between the first query and wait is
    // buffered by the OS watcher and cannot be missed.
    let event_wakeup = if parsed.follow {
        let path = crate::broker_db_path(broker.main_root())?;
        Some(super::event_watch::EventWakeup::watch_database(&path).map_err(UsageError::Message)?)
    } else {
        None
    };
    // --follow survives transient read errors (e.g. a checkpoint
    // or a busy writer) with bounded retries instead of dying.
    let mut consecutive_errors = 0u32;
    loop {
        let events = match if let Some(session_id) = parsed.session {
            broker.store().session_events_after_filtered(
                session_id,
                cursor,
                1000,
                parsed.kind.as_deref(),
            )
        } else {
            broker
                .store()
                .events_after_filtered(cursor, 1000, parsed.kind.as_deref())
        } {
            Ok(events) => {
                consecutive_errors = 0;
                events
            }
            Err(err) if parsed.follow && consecutive_errors < 5 => {
                consecutive_errors += 1;
                eprintln!("events: transient read error ({err}); retrying");
                if let Some(event_wakeup) = &event_wakeup {
                    event_wakeup
                        .wait_timeout(std::time::Duration::from_millis(700))
                        .map_err(UsageError::Message)?;
                }
                continue;
            }
            Err(err) => return Err(err.into()),
        };
        for event in &events {
            cursor = event.id;
            if parsed.json {
                out!("{}", serde_json::to_string(event)?);
            } else {
                out!(
                    "{:<6} {} {:<28} sid={} {}",
                    event.id,
                    event.ts,
                    event.kind,
                    event
                        .session_id
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "-".into()),
                    event.payload_json.as_deref().unwrap_or(""),
                );
            }
        }
        if !parsed.follow {
            break;
        }
        // A full page may have more rows behind it already. Waiting for a
        // future database write here would strand that backlog indefinitely.
        if events.len() == 1000 {
            continue;
        }
        if let Some(event_wakeup) = &event_wakeup {
            event_wakeup.wait().map_err(UsageError::Message)?;
        }
    }
    Ok(())
}

/// `broker metrics`.
pub(super) fn run_metrics(parsed: Parsed) -> Result<(), UsageError> {
    let output_format =
        parsed
            .output_format
            .as_deref()
            .unwrap_or(if parsed.json { "json" } else { "table" });
    if !matches!(output_format, "json" | "table") {
        return Err(UsageError::Message(
            "--format must be `json` or `table`".into(),
        ));
    }
    if parsed.json && output_format == "table" {
        return Err(UsageError::Message(
            "--json cannot be combined with --format table".into(),
        ));
    }
    if let Some(raw) = &parsed.scorecard {
        return super::scorecard::run(&parsed, raw, output_format);
    }
    let window_seconds = parse_metrics_window(parsed.window.as_deref().unwrap_or("24h"))?;
    let now = crate::audit::utc_now_ms();
    let from_ms =
        now.saturating_sub(i64::try_from(window_seconds.saturating_mul(1_000)).unwrap_or(i64::MAX));
    let since_utc = crate::audit::format_utc_ms(from_ms);
    let mut report = crate::metric_window::enabled().then(|| crate::metric_window::Report {
        window: crate::insights::Window {
            from_ms,
            until_ms: now,
        },
        series: Default::default(),
    });
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let repository_root = broker.main_root().to_path_buf();
    let optimization = broker.store().broker_optimization_metrics(
        &repository_root,
        &since_utc,
        window_seconds,
        report.as_mut(),
    )?;
    // Gate executions (pass/fail) vs cache hits with saved time.
    let executed = match report.as_mut() {
        Some(r) => broker.store().metric_gates(r)?,
        None => broker.store().gate_execution_totals()?,
    };
    let mut events = |kind: &'static str| match report.as_mut() {
        Some(r) => broker.store().metric_events(kind, r),
        None => broker
            .store()
            .events_after_filtered(0, i64::MAX, Some(kind)),
    };
    let cached = events("gate.cached")?;
    let saved_ms: i64 = cached
        .iter()
        .filter_map(|e| e.payload_json.as_deref())
        .filter_map(|p| serde_json::from_str::<serde_json::Value>(p).ok())
        .filter_map(|v| v.get("saved_ms").and_then(|s| s.as_i64()))
        .sum();
    let conflicts = events("merge.conflict")?.len();
    let overlaps = events("lease.overlap")?.len();

    // Command latency from the safe telemetry file.
    // (calls, total_ms, total_output_bytes, calls_that_recorded_bytes).
    // The last field matters because lines written before output
    // accounting existed carry no size; averaging over every call would
    // silently understate the cost of the ones that do.
    let mut commands: std::collections::BTreeMap<String, (i64, i64, i64, i64)> =
        std::collections::BTreeMap::new();
    let metrics_path = broker
        .main_root()
        .join(".aethyme/logs/command-metrics.jsonl");
    let observe = |v: &serde_json::Map<String, serde_json::Value>| {
        let name = v
            .get("command")
            .and_then(|c| c.as_str())
            .unwrap_or("?")
            .to_string();
        let ms = v.get("duration_ms").and_then(|d| d.as_i64()).unwrap_or(0);
        let bytes = v.get("output_bytes").and_then(|b| b.as_i64());
        let entry = commands.entry(name).or_insert((0, 0, 0, 0));
        entry.0 += 1;
        entry.1 += ms;
        if let Some(bytes) = bytes {
            entry.2 += bytes;
            entry.3 += 1;
        }
    };
    let by_release = if let Some(r) = report.as_mut() {
        crate::metric_window::history::read(
            &metrics_path,
            r.window,
            r.series.entry("commands").or_default(),
            observe,
        )
    } else if let Ok(text) = std::fs::read_to_string(&metrics_path) {
        let _span = crate::phase_telemetry::span("metrics_command_history");
        crate::scoreboard::summarize(text.lines(), observe)
    } else {
        serde_json::Value::Array(Vec::new())
    };

    const FAILURE_WINDOW_DAYS: i64 = 7;
    let failed = match report.as_mut() {
        Some(r) => broker
            .store()
            .metric_events(crate::events::BROKER_COMMAND_FAILED, r)?,
        None => broker.store().recent_events_of_kind(
            crate::events::BROKER_COMMAND_FAILED,
            now_ms() - FAILURE_WINDOW_DAYS * 24 * 60 * 60 * 1000,
            50_000,
        )?,
    };
    let failed: Vec<(String, u64, String, Option<String>)> = failed
        .iter()
        .filter_map(|event| {
            serde_json::from_str::<serde_json::Value>(event.payload_json.as_deref()?).ok()
        })
        .filter_map(|payload| {
            Some((
                payload.get("command_surface")?.as_str()?.to_string(),
                payload.get("exit_code")?.as_u64()?,
                payload
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("(no message recorded)")
                    .to_string(),
                payload
                    .get("failure_class")
                    .and_then(|class| class.as_str())
                    .map(str::to_string),
            ))
        })
        .collect();
    let wrapped_command_failures = failed
        .iter()
        .filter(|(_, _, _, class)| {
            class.as_deref() == Some(crate::scoreboard::WRAPPED_COMMAND_FAILED)
        })
        .count();
    let failure_reasons =
        crate::scoreboard::failure_reasons(failed.iter().map(|(command, exit, message, class)| {
            (command.as_str(), *exit, message.as_str(), class.as_deref())
        }));

    if output_format == "json" {
        let mut out = serde_json::json!({
            "optimization": optimization,
            "failure_reasons": {
                "window_days": FAILURE_WINDOW_DAYS,
                "failures": failed.len() - wrapped_command_failures,
                "wrapped_command_failures": wrapped_command_failures,
                "commands": failure_reasons,
            },
            "gates_executed": executed.iter().map(|(g, n, ms)| serde_json::json!({
                "gate": g, "runs": n, "total_ms": ms,
            })).collect::<Vec<_>>(),
            "gate_cache_hits": cached.len(),
            "gate_time_saved_ms": saved_ms,
            "conflicts_caught_pre_gate": conflicts,
            "overlaps_warned": overlaps,
            "commands": commands.iter().map(|(name, (count, ms, bytes, sized))| serde_json::json!({
                "command": name, "count": count, "total_ms": ms,
                "total_output_bytes": bytes, "output_sampled_calls": sized,
            })).collect::<Vec<_>>(),
            "by_release": by_release,
        });
        if let Some(r) = &report {
            out["measurement"] = r.json();
            out["failure_reasons"]["window_days"] =
                serde_json::json!(window_seconds as f64 / 86_400.0);
            out["failure_reasons"]["window_seconds"] = window_seconds.into();
        }
        out!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        if let Some(r) = &report {
            out!(
                "UTC window [{}, {})",
                since_utc,
                crate::audit::format_utc_ms(now)
            );
            for (name, sample) in &r.series {
                out!(
                    "  {name} {} n={} scanned={} excluded={} invalid={} unattributed={} truncated={}",
                    sample.state(),
                    sample.included,
                    sample.scanned,
                    sample.excluded,
                    sample.invalid,
                    sample.unattributed,
                    sample.truncated
                );
            }
            out!("  starvation is a live snapshot");
            for release in by_release.as_array().into_iter().flatten() {
                out!(
                    "  release {} calls={}",
                    release["aethyme_version"],
                    release["calls"]
                );
            }
            out!(
                "  failures={} wrapped={}",
                failed.len() - wrapped_command_failures,
                wrapped_command_failures
            );
        }
        let throughput = optimization.get("throughput").expect("metrics throughput");
        let conflicts = optimization.get("conflicts").expect("metrics conflicts");
        out!("Optimization metrics (last {}s):", window_seconds);
        out!(
            "  {} session(s), {} consolidated PR(s), compression {:.2}:1, {:.2} session(s)/hour",
            throughput["sessions_pushed"].as_u64().unwrap_or(0),
            throughput["consolidated_prs_pushed"].as_u64().unwrap_or(0),
            throughput["compression_ratio"].as_f64().unwrap_or(0.0),
            throughput["sessions_per_hour"].as_f64().unwrap_or(0.0),
        );
        out!(
            "  conflicts: {}/{} rebased session(s), {} train bisection(s)",
            conflicts["sessions_with_conflict"].as_u64().unwrap_or(0),
            conflicts["sessions_with_rebase"].as_u64().unwrap_or(0),
            conflicts["train_bisections"].as_u64().unwrap_or(0),
        );
        for (name, value) in [
            (
                "session lead",
                &optimization["latency_ms"]["session_lead_time"],
            ),
            ("gate", &optimization["latency_ms"]["gate_execution"]),
            ("rebase", &optimization["latency_ms"]["rebase_sync"]),
            (
                "conflict resolution",
                &optimization["latency_ms"]["conflict_resolution"],
            ),
        ] {
            out!(
                "  {name:<20} p50={}ms p95={}ms p99={}ms",
                metric_value(&value["p50"]),
                metric_value(&value["p95"]),
                metric_value(&value["p99"]),
            );
        }
        out!(
            "  starvation: {} active session(s)",
            optimization["starvation"]["count"].as_u64().unwrap_or(0),
        );
        out!("  conflict hotspots:");
        for hotspot in optimization["conflicts"]["conflict_hotspots"]
            .as_array()
            .into_iter()
            .flatten()
        {
            out!(
                "    {} ({})",
                hotspot["path"].as_str().unwrap_or("?"),
                hotspot["count"]
            );
        }
        out!("Gate executions:");
        for (gate, runs, ms) in &executed {
            out!("  {gate:<20} {runs} run(s), {ms}ms total");
        }
        out!(
            "Cache hits: {} (≈{}s of checks skipped)",
            cached.len(),
            saved_ms / 1000
        );
        out!("Conflicts caught before any gate ran: {conflicts}");
        out!("Overlap warnings: {overlaps}");
        out!("Broker command overhead:");
        for (name, (count, ms, bytes, sized)) in &commands {
            let output = if *sized == 0 {
                "output not sampled".to_string()
            } else {
                format!("{} per call", human_bytes((*bytes / sized.max(&1)) as u64))
            };
            out!(
                "  {name:<20} {count} call(s), {ms}ms total, {}ms avg, {output}",
                ms / count.max(&1),
            );
        }
        // Output size is what an agent pays per turn, so name the
        // worst offender rather than leaving it to be spotted in a table.
        if let Some((name, (_, _, bytes, sized))) = commands
            .iter()
            .filter(|(_, (_, _, _, sized))| *sized > 0)
            .max_by_key(|(_, (_, _, bytes, sized))| bytes / sized.max(&1))
        {
            out!(
                "Largest agent-facing output: {name} at {} per call over {sized} sampled call(s)",
                human_bytes((*bytes / sized.max(&1)) as u64)
            );
        }
    }
    Ok(())
}

fn metric_value(value: &serde_json::Value) -> String {
    value
        .as_i64()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "n/a".into())
}

fn parse_metrics_window(value: &str) -> Result<u64, UsageError> {
    let (number, unit) = value.split_at(
        value
            .find(|character: char| !character.is_ascii_digit())
            .unwrap_or(value.len()),
    );
    let amount = number
        .parse::<u64>()
        .ok()
        .filter(|amount| *amount > 0)
        .ok_or_else(|| {
            UsageError::Message("--window must be a positive duration such as 24h".into())
        })?;
    let multiplier = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3_600,
        "d" => 86_400,
        "w" => 604_800,
        _ => {
            return Err(UsageError::Message(
                "--window supports seconds, minutes, hours, days or weeks (s/m/h/d/w)".into(),
            ));
        }
    };
    amount
        .checked_mul(multiplier)
        .ok_or_else(|| UsageError::Message("--window is too large".into()))
}

/// `broker doctor`.
pub(super) fn run_doctor(parsed: Parsed) -> Result<(), UsageError> {
    match parsed.positional.first().map(String::as_str) {
        None => {}
        Some("plan") if parsed.positional.len() == 1 => return run_doctor_plan(&parsed),
        Some("apply") if parsed.positional.len() == 1 => return run_doctor_apply(&parsed),
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown doctor action {other:?}; expected `doctor`, `doctor plan` or `doctor apply --confirm <sha256>`"
            )));
        }
    }
    let command_started = std::time::Instant::now();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let mut report = if parsed.fix_version {
        broker.doctor_with_version_fix()?
    } else {
        broker.doctor()?
    };
    // Blocker enrichment used to run after `doctor()` dropped its Git
    // deadline, so the command could exceed its interactive budget while
    // resolving the repository identity. It is supplemental: if any doctor
    // check was cut, or the command envelope is spent, report it as unknown.
    let blocker_deadline = command_started + std::time::Duration::from_secs(9);
    let blocker_report =
        if report.deferred_checks.is_empty() && std::time::Instant::now() < blocker_deadline {
            let _git_deadline = crate::git::limit_git_until(blocker_deadline);
            let blockers = broker.blockers();
            if std::time::Instant::now() < blocker_deadline {
                blockers
            } else {
                report.deferred_checks.push("blockers".into());
                report.budget_cut.push("blockers".into());
                doctor_blockers_deferred()
            }
        } else {
            report.deferred_checks.push("blockers".into());
            report.budget_cut.push("blockers".into());
            doctor_blockers_deferred()
        };
    report.deferred_checks.sort();
    report.deferred_checks.dedup();
    report.budget_cut.sort();
    report.budget_cut.dedup();
    if parsed.json {
        let mut value = serde_json::to_value(&report)?;
        value["blockers"] = serde_json::to_value(&blocker_report.blockers)?;
        if !blocker_report.unavailable.is_empty() {
            value["blocker_sources_unavailable"] =
                serde_json::to_value(&blocker_report.unavailable)?;
        }
        out!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        out!("integrity: {}", report.integrity);
        out!(
            "version: {} — {}",
            report.version.status.as_str(),
            report.version.message
        );
        if let Some(revision) = report.version.binary.revision.as_ref().or(report
            .version
            .binary
            .describe
            .as_ref())
        {
            out!(
                "  binary: aethyme {} ({revision})",
                report.version.binary.version
            );
        } else {
            out!("  binary: aethyme {}", report.version.binary.version);
        }
        if let Some(path) = &report.version.binary.path {
            out!("  path: {path}");
        }
        if report.version.repo_is_aethyme_source {
            let integration = report
                .version
                .integration_describe
                .as_deref()
                .or(report.version.integration_head.as_deref())
                .unwrap_or("unknown");
            out!(
                "  integration: {} {integration}",
                report.version.integration_branch
            );
        }
        if let Some(movement) = &report.integration_movement {
            out!("integration movement: {}", movement.message);
            out!(
                "  head: {} @ {}",
                movement.branch,
                short_commit(&movement.head)
            );
            for session in movement.live_sessions.iter().take(5) {
                out!(
                    "  live session {} {} {}",
                    session.id,
                    session.status.as_str(),
                    session.branch
                );
            }
            if movement.live_sessions.len() > 5 {
                out!(
                    "  and {} more live {}",
                    movement.live_sessions.len() - 5,
                    plural(movement.live_sessions.len() - 5, "session", "sessions")
                );
            }
            for command in &movement.commands {
                out!("  run: {command}");
            }
        }
        render_unpushed_work(&report.unpushed_work);
        if !report.budget_cut.is_empty() {
            out!(
                "inspection budget: {} cut short; what it did not reach is unknown, not healthy",
                report.budget_cut.join(", ")
            );
        }
        render_recent_command_failures(&report.recent_command_failures);
        if let Some(finding) = &report.hooks_path {
            out!("git hooks: {}", finding.message());
            out!("  resolved: {}", finding.resolved);
            out!("  fix: {}", finding.fix);
        }
        for metric in &report.environment_budgets_over {
            out!(
                "environment budget over: {} p50 {:.1} > budget {} {}",
                metric.metric,
                metric.p50.unwrap_or_default(),
                metric.budget.unwrap_or_default(),
                if metric.unit == "seconds" { "s" } else { "MiB" },
            );
            out!("  run: aethyme env budgets");
        }
        for recovery in &report.preparation_rotation_recovery {
            out!(
                "preparation-cache rotation recovery {}",
                crate::preparation::recovery_state::describe(recovery)
            );
            if recovery.state != crate::RotationRecoveryState::Complete {
                out!(
                    "  progress is kept between attempts; run: aethyme broker submit prepare --session <id>"
                );
            }
        }
        if let Some(latest) = report.automation_issue_refusals.last() {
            out!(
                "automation issues refused: {} kept, latest {} for {} ({})",
                report.automation_issue_refusals.len(),
                latest.code,
                latest.fingerprint,
                latest.repository
            );
            if report
                .automation_issue_refusals
                .iter()
                .any(|refusal| refusal.code == "automation_issues_denied")
            {
                out!(
                    "  outcomes stay local while [automation] issues is not \"allow\" on the default branch"
                );
            }
        }
        if let Some(leftover) = &report.leftover_integration_work {
            out!(
                "integration leftover work: {} [{}]",
                leftover.summary,
                leftover.severity.as_str()
            );
            for evidence in &leftover.evidence {
                out!("  {evidence}");
            }
            for command in &leftover.commands {
                out!("  run: {command}");
            }
        }
        if let Some(repair) = &report.version_repair {
            out!(
                "version repair: {} — {}",
                repair.status.as_str(),
                repair.message
            );
            if repair.attempted {
                out!("  duration: {}ms", repair.duration_ms);
                if let Some(code) = repair.exit_code {
                    out!("  exit: {code}");
                }
                for step in &repair.steps {
                    out!(
                        "  {} {}: {}",
                        step.component,
                        step.action,
                        if step.success { "pass" } else { "fail" }
                    );
                    out!("    command: {}", step.command.join(" "));
                    if let Some(code) = step.exit_code {
                        out!("    exit: {code}");
                    }
                }
                if repair.steps.is_empty() {
                    out!("  command: {}", repair.command.join(" "));
                }
            }
            if !repair.stdout_tail.is_empty() {
                out!("  stdout tail:");
                for line in &repair.stdout_tail {
                    out!("    {line}");
                }
            }
            if !repair.stderr_tail.is_empty() {
                out!("  stderr tail:");
                for line in &repair.stderr_tail {
                    out!("    {line}");
                }
            }
        }
        if report.missing_worktrees.is_empty() {
            out!("worktrees: all live session worktrees exist");
        } else {
            for id in &report.missing_worktrees {
                out!("worktrees: session {id} worktree is missing (adopt gone stale?)");
            }
        }
        if report.orphaned_pidfiles.is_empty() {
            out!("gate runs: no orphaned pidfiles");
        } else {
            for name in &report.orphaned_pidfiles {
                out!("gate runs: orphaned pidfile removed: {name}");
            }
        }
        if blocker_report.blockers.is_empty() && blocker_report.unavailable.is_empty() {
            out!("blockers: none");
        } else {
            render_blockers(&blocker_report);
        }
        out!(
            "retention: {} rows, {} files, {} worktrees, {} retained, {} reclaimable; {} protected findings",
            report.retention.candidate_rows,
            report.retention.candidate_files,
            report.retention.candidate_worktrees,
            human_bytes(report.retention.estimated_retained_bytes),
            human_bytes(report.retention.estimated_reclaimable_bytes),
            report.retention.blockers,
        );
        for warning in &report.retention.retention_config_warnings {
            out!("  retention warning: {warning}");
        }
        let closed = &report.retention.closed_worktrees;
        if let Some(command) = closed.command.as_deref() {
            out!(
                "  retention: {} closed {} still on disk ({}{}){}; see which GC would reclaim with `{command}`",
                closed.count,
                crate::broker::plural_word(
                    closed.count,
                    "session's checkout",
                    "sessions' checkouts"
                ),
                if closed.unmeasured_count > 0 {
                    "at least "
                } else {
                    ""
                },
                human_bytes(closed.estimated_bytes),
                if closed.adopted_count > 0 {
                    format!(
                        ", plus {} adopted that GC never removes",
                        closed.adopted_count
                    )
                } else {
                    String::new()
                },
            );
        }
        if closed.eligibility_not_inspected_count > 0 {
            out!(
                "  retention: {} retained {} not inspected for cleanup eligibility within the {} s health-check budget; see all of them with `aethyme broker gc plan`",
                closed.eligibility_not_inspected_count,
                crate::broker::plural_word(
                    closed.eligibility_not_inspected_count,
                    "worktree was",
                    "worktrees were",
                ),
                crate::HEALTH_CHECK_ELIGIBILITY_BUDGET.as_secs(),
            );
        }
        // Doctor takes the recorded-size path, so its byte figures
        // can be floors. Say so before the budget line: a floor
        // under the budget is not a pass, it is an unanswered
        // question, and reporting only the pass is how the budget
        // stopped meaning anything (#176).
        if report.retention.unmeasured_directory_count > 0 {
            out!(
                "  retention: {} retained {} never been sized; byte totals above are a floor -- measure with `aethyme broker gc plan`",
                report.retention.unmeasured_directory_count,
                crate::broker::plural_word(
                    report.retention.unmeasured_directory_count,
                    "directory has",
                    "directories have",
                ),
            );
        }
        match report.retention.budget_verdict {
            crate::BudgetVerdict::Over => out!(
                "  warning: retained storage exceeds the configured {} budget; review `aethyme broker gc plan`",
                human_bytes(report.retention.policy.retained_bytes_budget)
            ),
            crate::BudgetVerdict::Unknown => out!(
                "  warning: cannot tell whether retained storage is within the configured {} budget; run `aethyme broker gc plan`",
                human_bytes(report.retention.policy.retained_bytes_budget)
            ),
            crate::BudgetVerdict::Within | crate::BudgetVerdict::Unset => {}
        }
        if let Some(digest) = &report.retention.pending_recovery_digest {
            out!("  recovery pending: aethyme broker gc apply --confirm {digest}");
        }
        if report.retention.artifact_worktrees_not_scanned > 0 {
            out!(
                "  retention: {} retained {} not searched for build output within the {} s health-check budget; see all of them with `aethyme broker gc plan`",
                report.retention.artifact_worktrees_not_scanned,
                crate::broker::plural_word(
                    report.retention.artifact_worktrees_not_scanned,
                    "worktree was",
                    "worktrees were",
                ),
                crate::gc::HEALTH_CHECK_ARTIFACT_SCAN_BUDGET.as_secs(),
            );
        }
        out!("debris across stores and the container runtime: `aethyme broker status doctor plan`");
        if report.healthy() {
            out!("doctor: healthy");
        } else {
            return Err(UsageError::Message("doctor found problems".into()));
        }
    }
    Ok(())
}

fn doctor_blockers_deferred() -> crate::BlockerReport {
    crate::BlockerReport {
        unavailable: vec![crate::BlockerSourceError {
            source: "broker blockers",
            error: "inspection budget expired before blocker sources were checked".into(),
        }],
        ..crate::BlockerReport::default()
    }
}

/// `broker doctor plan`: every debris item across stores, read-only.
fn run_doctor_plan(parsed: &Parsed) -> Result<(), UsageError> {
    let mut broker = open_broker(true)?;
    let runtime = crate::CliContainerRuntime::discover();
    let plan = broker.debris_plan(
        runtime
            .as_ref()
            .map(|runtime| runtime as &dyn crate::ContainerRuntime),
    );
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    match &plan.runtime {
        None => out!(
            "container runtime: none found (set {})",
            crate::CONTAINER_RUNTIME_ENV
        ),
        Some(runtime) if runtime.available => out!("container runtime: {}", runtime.name),
        Some(runtime) => out!(
            "container runtime: {} unavailable: {}",
            runtime.name,
            runtime.error.as_deref().unwrap_or("unknown error")
        ),
    }
    for source in &plan.unavailable {
        out!(
            "warning: {} not read: {}; this plan is incomplete, not clean",
            source.source,
            source.error
        );
    }
    if plan.items.is_empty() {
        out!("debris: none");
    }
    for item in &plan.items {
        let owner = match item.owner {
            crate::DebrisOwner::Dead => "owner gone",
            crate::DebrisOwner::Live => "owner live",
            crate::DebrisOwner::Unknown => "owner unknown",
        };
        let action = match item.action {
            crate::DebrisAction::Remove => "remove",
            crate::DebrisAction::Report => "keep",
        };
        out!(
            "{action} {} [{}] {}: {}",
            item.id,
            item.kind,
            owner,
            item.reason
        );
        if let Some(clear) = &item.clear {
            out!("  run: {clear}");
        }
    }
    if let Some(paired) = &plan.paired_recovery {
        out!("ordered recovery for {}:", paired.blockers.join(" + "));
        for (index, step) in paired.steps.iter().enumerate() {
            out!("  {}. {step}", index + 1);
        }
    }
    out!("digest: {}", plan.digest);
    if plan.removable_count > 0 {
        out!(
            "apply: aethyme broker status doctor apply --confirm {}",
            plan.digest
        );
    }
    Ok(())
}

/// `broker doctor apply --confirm <sha256>`: remove what a reviewed plan
/// marked removable, judged again now.
fn run_doctor_apply(parsed: &Parsed) -> Result<(), UsageError> {
    let Some(confirm) = parsed.confirm.as_deref() else {
        return Err(UsageError::Message(
            "doctor apply needs --confirm <sha256> from `aethyme broker status doctor plan`".into(),
        ));
    };
    let mut broker = open_broker(false)?;
    let runtime = crate::CliContainerRuntime::discover();
    let outcome = broker.apply_debris_plan(
        runtime
            .as_ref()
            .map(|runtime| runtime as &dyn crate::ContainerRuntime),
        confirm,
    )?;
    match outcome {
        crate::DebrisApplyOutcome::Applied(report) => {
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                for removal in &report.removals {
                    match &removal.error {
                        None => out!("removed {}", removal.id),
                        Some(error) => out!("not removed {}: {error}", removal.id),
                    }
                }
                out!(
                    "doctor apply: {} removed, {} kept",
                    report
                        .removals
                        .iter()
                        .filter(|removal| removal.removed)
                        .count(),
                    report.kept
                );
            }
            if report.removals.iter().any(|removal| !removal.removed) {
                return Err(UsageError::SilentExit(crate::exit_status::FAILED));
            }
            Ok(())
        }
        crate::DebrisApplyOutcome::StaleDigest { expected, current } => {
            if parsed.json {
                out!(
                    "{}",
                    serde_json::json!({
                        "refused": "stale_digest",
                        "expected": expected,
                        "current": current,
                    })
                );
                return Err(UsageError::SilentExit(crate::exit_status::REFUSED));
            }
            Err(UsageError::Exit {
                message: format!(
                    "doctor apply refused: the plan changed since it was reviewed (reviewed {expected}, now {current}); nothing was removed. Run `aethyme broker status doctor plan` again"
                ),
                code: crate::exit_status::REFUSED,
            })
        }
    }
}

/// `broker init`.
pub(super) fn run_init(parsed: Parsed) -> Result<(), UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let report = crate::init::guided_init(&cwd)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        out!("Phase 1/4 — certify (read-only):");
        print_checks(&report.certify.checks);
        let Some(scaffold) = &report.scaffold else {
            out!();
            return Err(UsageError::Message(
                "certification failed — fix the FAIL items above, then re-run \
                 `aethyme init` (nothing was written)"
                    .into(),
            ));
        };
        out!();
        out!("Phase 2/4 — scaffold (deterministic, only-if-missing):");
        print_checks(&scaffold.checks);
        out!();
        out!("Phase 3/4 — gates draft (adaptive):");
        match &report.gates {
            Some(gates) => print_checks(&gates.checks),
            None => out!(
                "{:<8} {:<28} .aethyme/gates.toml already present — drafting skipped",
                "skip",
                "gates.draft"
            ),
        }
        out!();
        out!("Phase 4/4 — prepare draft (adaptive):");
        match &report.prepare {
            Some(prepare) => print_checks(&prepare.checks),
            None => out!(
                "{:<8} {:<28} .aethyme/prepare.toml already present — drafting skipped",
                "skip",
                "prepare.draft"
            ),
        }
        out!();
        let write_checks: Vec<&crate::init::Check> = scaffold
            .checks
            .iter()
            .chain(report.gates.iter().flat_map(|g| g.checks.iter()))
            .chain(report.prepare.iter().flat_map(|p| p.checks.iter()))
            .collect();
        let existing: Vec<&str> = write_checks
            .iter()
            .filter(|c| c.status == crate::init::CheckStatus::Pass)
            .map(|c| c.id)
            .collect();
        if !existing.is_empty() {
            out!("Already existed (untouched): {}", existing.join(", "));
        }
        if report.changed {
            out!("Created this run:");
            for check in write_checks
                .iter()
                .filter(|c| c.status == crate::init::CheckStatus::Created)
            {
                out!("  - {} — {}", check.id, check.detail);
            }
        } else {
            out!(
                "Nothing created — this repository was already set up \
                 (init is idempotent)."
            );
        }
        out!();
        out!("Repository initialized.");
        out!();
        out!(
            "{}",
            crate::render_readiness_text(&report.readiness).trim_end()
        );
        out!();
        out!("Product knowledge: `aethyme knowledge coverage` shows which source has it.");
    }
    if !report.certified() {
        return Err(UsageError::Message("initialization failed".into()));
    }
    Ok(())
}

/// `broker certify` | `broker scaffold`.
pub(super) fn run_certify_scaffold(parsed: Parsed, subcommand: &str) -> Result<(), UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let report = if subcommand == "certify" {
        crate::init::certify(&cwd)?
    } else {
        crate::init::scaffold(&cwd)?
    };
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_checks(&report.checks);
        out!();
        if report.certified() {
            if subcommand == "certify" {
                out!("Certified (read-only — nothing written).");
            } else {
                out!("Scaffolding done — review the drafts, then run `aethyme certify`.");
            }
        } else {
            return Err(UsageError::Message("FAIL items above must be fixed".into()));
        }
    }
    if !report.certified() {
        return Err(UsageError::Message("certification failed".into()));
    }
    Ok(())
}

/// Failed broker commands of the last day with the error each printed, so a
/// failure can be explained after the terminal that showed it is gone.
fn render_recent_command_failures(failures: &[crate::RecentCommandFailure]) {
    if failures.is_empty() {
        return;
    }
    let now = crate::clock::epoch_ms();
    out!(
        "recent command failures: {} in the last day (newest first)",
        failures.len()
    );
    for failure in failures {
        let session = failure
            .session_id
            .map(|id| format!(" session {id}"))
            .unwrap_or_default();
        let exit = failure
            .exit_code
            .map(|code| format!(" exit {code}"))
            .unwrap_or_default();
        out!(
            "  {} ago{session}: {}{exit}: {}",
            crate::unpushed::describe_age(now.saturating_sub(failure.ts)),
            failure.command_surface,
            failure
                .message
                .as_deref()
                .unwrap_or("(no message recorded)"),
        );
    }
    out!("  all: aethyme broker advanced events --kind broker.command.failed");
}

/// Who is blocked on which broker lock or lease, longest wait first (#494).
fn render_waiters(waiters: &[crate::CurrentWaiter]) {
    if waiters.is_empty() {
        return;
    }
    out!();
    out!("Waiting on locks and leases:");
    for waiter in waiters {
        out!("  {}", crate::waiters::describe(waiter));
    }
}

/// Doctor's view of committed work only this machine holds. Status carries
/// the same facts as advice rows; doctor lists them because it is where an
/// operator looks when asking "is anything at risk here?".
fn render_unpushed_work(report: &crate::UnpushedWorkReport) {
    if report.is_empty() {
        return;
    }
    let now = crate::clock::epoch_ms();
    let age =
        |at: Option<i64>| crate::unpushed::describe_age(now.saturating_sub(at.unwrap_or(now)));
    out!(
        "unpushed work: {} {} with commits on no remote{}",
        report.sessions.len(),
        plural(report.sessions.len(), "session", "sessions"),
        if report.push_session_branches {
            ""
        } else {
            " (push lane not enabled: [delivery] push_session_branches)"
        }
    );
    for work in &report.sessions {
        out!(
            "  session {} {}: {} {}, oldest {} old [{}]",
            work.session_id,
            work.branch,
            work.unpushed_commits,
            plural(work.unpushed_commits as usize, "commit", "commits"),
            age(work.oldest_unpushed_at_ms),
            work.severity.as_str()
        );
        out!("    run: {}", work.command);
    }
    if let Some(integration) = &report.integration {
        out!(
            "  {}: {} {} {} lacks ({} on no remote), oldest {} old [{}]",
            integration.branch,
            integration.unpublished_commits,
            plural(
                integration.unpublished_commits as usize,
                "commit",
                "commits"
            ),
            integration.upstream_ref,
            integration.on_no_remote,
            age(integration.oldest_unpublished_at_ms),
            integration.severity.as_str()
        );
    }
    if !report.not_inspected_sessions.is_empty() {
        out!(
            "  not inspected within the time budget (unpushed work unknown): {} {}",
            plural(report.not_inspected_sessions.len(), "session", "sessions"),
            report
                .not_inspected_sessions
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}
