//! `broker status`.

use super::*;

/// `broker status`.
pub(in super::super) fn run_status(parsed: Parsed) -> Result<(), UsageError> {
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
    let gc_service_may_repair = super::super::gc_service_may_repair(&parsed);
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
            super::super::status_extras::routine_session_block(&broker, session_id, &coordination)?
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
            let mut value = super::super::status_revision::render_session(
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
                super::super::status_extras::render_routine_session(&block, true)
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
            super::super::status_compact::CompactStatus::from_brief(brief, context)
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
                super::super::status_revision::render(
                    value,
                    broker.main_root(),
                    None,
                    parsed.status_revision.as_deref(),
                )?
            };
            value["form"] = serde_json::json!(StatusForm::Compact.as_str());
            value["hint"] = serde_json::json!(super::super::status_extras::COMPACT_HINT);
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
            evidence_truncated =
                super::super::status_extras::cap_document_advice_evidence(&mut value);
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
        let evidence_truncated =
            super::super::status_extras::cap_document_advice_evidence(&mut value);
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
