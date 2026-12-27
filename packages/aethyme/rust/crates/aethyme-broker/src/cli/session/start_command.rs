//! `broker start`.

use super::*;

/// `broker start`.
pub(super) fn record_start_response_timings(
    phases: &mut std::collections::BTreeMap<String, u64>,
    command_started: std::time::Instant,
    response_started: std::time::Instant,
) {
    phases.insert(
        "response_preparation".into(),
        u64::try_from(response_started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    // Excludes serialization/output and metric persistence; the outer command
    // metric measures through output. Totals overlap the individual phases.
    phases.insert(
        "total_before_output".into(),
        u64::try_from(command_started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    telemetry::set_command_metric_details(serde_json::json!({"phase_timings_ms": phases}));
}

pub(super) fn record_start_render_timings(
    phases: &mut std::collections::BTreeMap<String, u64>,
    render_started: std::time::Instant,
) {
    phases.insert(
        "human_render_and_advisories".into(),
        u64::try_from(render_started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    telemetry::set_command_metric_details(serde_json::json!({"phase_timings_ms": phases}));
}

pub(in super::super) fn run_start(parsed: Parsed) -> Result<(), UsageError> {
    let command_started = std::time::Instant::now();
    Broker::reject_integration_based_review_task(parsed.pull_request)?;
    let context = session_context(&parsed)?;
    let reuse_parsed = parsed.clone();
    let task = parsed
        .task
        .ok_or(UsageError::Message("start requires --task".into()))?;
    if parsed.stack_on.is_some() && parsed.base.is_some() {
        return Err(UsageError::Message(
            "--stack-on and --base cannot be combined: a stacked session starts at its parent's tip"
                .into(),
        ));
    }
    let open_started = std::time::Instant::now();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    warn_stale_broker_binary(&broker);
    let agent_identity = session_agent_identity(parsed.agent.as_deref());
    let open_ms = u64::try_from(open_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    // `--stack-on` resolves the parent before any worktree exists; its tip is
    // the explicit base. Without it, a start run from inside another live
    // session's worktree is pointed at the flag rather than guessed at.
    let stack_plan = match parsed.stack_on {
        Some(parent) => Some(broker.stack_start_plan(parent)?),
        None => None,
    };
    let stack_hint = if stack_plan.is_none() && parsed.base.is_none() {
        stack_on_hint(&broker)
    } else {
        None
    };
    let explicit_base = stack_plan
        .as_ref()
        .map(|plan| plan.parent_tip.clone())
        .or_else(|| parsed.base.clone());
    // Checkout lifecycle phase 6: continue the caller's own idle or parked
    // session for the same work instead of creating another. `--new`, an
    // explicit base and a stacked start always create.
    let reuse_plan = plan_start_reuse(
        &mut broker,
        &task,
        agent_identity.as_deref(),
        parsed.tab_name.as_ref(),
    );
    if !parsed.new_session
        && explicit_base.is_none()
        && let Some(candidate) = reuse_plan.reuse.clone()
    {
        let auto = AutoReuse {
            force_new: format!(
                "aethyme broker start --new --task {}",
                crate::broker::shell_quote(&task)
            ),
            candidate,
        };
        let mut adopt = reuse_parsed;
        adopt.reuse = true;
        adopt.positional = vec![auto.candidate.worktree_path.clone()];
        adopt.task = Some(task.clone());
        let reused_id = auto.candidate.session_id;
        drop(broker);
        match run_adopt_with(adopt, Some(&auto)) {
            Ok(()) => return Ok(()),
            Err(error) => {
                let reason = match &error {
                    UsageError::Message(message) | UsageError::Exit { message, .. } => {
                        message.clone()
                    }
                    _ => "the reuse was refused".to_string(),
                };
                eprintln!(
                    "note: could not reuse session {reused_id} ({reason}); starting a new session instead"
                );
                broker = open_broker(parsed.read_only_snapshot)?;
            }
        }
    }
    let allocation_started = std::time::Instant::now();
    let allocation = {
        let _span = crate::phase_telemetry::span("session_start_checkout_prepare");
        broker.start_worktree_with_planned_paths_and_context_timed(
            &task,
            &parsed.planned_paths,
            agent_identity.as_deref(),
            context,
            explicit_base.as_deref(),
        )
    };
    let allocation_ms = u64::try_from(allocation_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let crate::broker::TimedStartReport {
        report,
        mut phase_timings_ms,
    } = match allocation {
        Ok(report) => report,
        Err(error) => {
            // A failed allocation has no report: preserve observed coarse
            // phases without claiming unobserved internal phases were zero.
            telemetry::set_command_metric_details(
                serde_json::json!({"phase_timings_ms": {"broker_open": open_ms, "session_allocation": allocation_ms}}),
            );
            return Err(error.into());
        }
    };
    phase_timings_ms.insert("broker_open".into(), open_ms);
    phase_timings_ms.insert("session_allocation".into(), allocation_ms);
    {
        use crate::session_churn::{ChurnEvent, record, record_prepare};
        record(broker.store_ref(), ChurnEvent::StartNew);
        record_prepare(
            broker.store_ref(),
            std::time::Duration::from_millis(allocation_ms),
        );
        if reuse_plan.duplicate_candidates > 0 {
            record(broker.store_ref(), ChurnEvent::StartDuplicateCandidate);
        }
        if !reuse_plan.suggestions.is_empty() {
            record(broker.store_ref(), ChurnEvent::StartReuseSuggested);
        }
    }
    let stack = match &stack_plan {
        Some(plan) => Some(broker.record_session_stack(report.session.id, plan)?),
        None => None,
    };
    if let Some(hint) = &stack_hint {
        eprintln!("{hint}");
    }
    let response_started = std::time::Instant::now();
    // One line on stderr, so `--json` stays parseable: agents that read the
    // primary checkout while it trails the default branch read stale code.
    {
        let _span = crate::phase_telemetry::span("main_checkout_reminder");
        if let Some(line) = crate::main_checkout_sync::start_reminder(
            broker.store_ref(),
            broker.main_root(),
            crate::clock::epoch_ms(),
        ) {
            eprintln!("{line}");
        }
    }
    // `start-agent` binds nothing: the agent it spawns is a different process
    // from its caller, and binds on its own first command.
    telemetry::set_metric_session(report.session.id);
    bind_caller_as_holder(broker.store(), report.session.id);
    let tab_rename = crate::chau7_mcp::rename_session_tab_if_applicable(
        &report.session,
        None,
        broker
            .main_root()
            .file_name()
            .and_then(|name| name.to_str()),
    );
    let guidance = crate::session_guidance::load(broker.main_root());
    let session = &report.session;
    let scratch_started = std::time::Instant::now();
    let scratch = broker.ensure_session_scratch(session.id);
    phase_timings_ms.insert(
        "session_scratch".into(),
        u64::try_from(scratch_started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    let planned_path_pr_overlaps = broker.cached_planned_path_pr_overlaps(
        session,
        &report.planned_explicit_leases,
        crate::clock::epoch_ms(),
    );
    let recipe = crate::broker::semantic_patch::recipe_name(&task).map(|name| {
        if report.start_base.evidence != crate::SessionStartBaseEvidence::FetchedDefaultBranch {
            return Err(
                "semantic patches require a session based on the fetched default branch".into(),
            );
        }
        let scratch_dir = scratch
            .path
            .as_deref()
            .ok_or("no session scratch directory")?;
        broker.prepare_semantic_patch(session, name, scratch_dir)
    });
    if parsed.json {
        let mut scopes = capture_declared_scopes(
            &mut broker,
            session.id,
            Some(task.as_str()),
            &parsed.declared_scopes,
            true,
        )?;
        match recipe {
            Some(Ok(candidate)) => scopes.semantic_patch = Some(candidate),
            Some(Err(warning)) => scopes.semantic_patch_warning = Some(warning),
            None => {}
        }
        let duplicates = broker.duplicate_work_for(session);
        record_start_response_timings(&mut phase_timings_ms, command_started, response_started);
        let rendered = session_action_json(
            &report,
            &tab_rename,
            Some(&guidance),
            &duplicates,
            Some(&scopes),
            planned_path_pr_overlaps.as_ref(),
            Some(&phase_timings_ms),
            Some(&scratch),
        )?;
        let reuse_note = (reuse_plan.duplicate_candidates > 0 || parsed.new_session)
            .then(|| reuse_suggestion_json(&reuse_plan, parsed.new_session));
        match (&stack, &stack_plan, reuse_note) {
            (None, _, None) => out!("{rendered}"),
            (stack, plan, reuse_note) => {
                let mut value: serde_json::Value = serde_json::from_str(&rendered)?;
                if let (Some(stack), Some(plan)) = (stack, plan) {
                    value["stack"] = serde_json::to_value(stack)?;
                    value["stack"]["parent_pushed"] = serde_json::json!(plan.parent_pushed);
                }
                if let Some(note) = reuse_note {
                    value["start_reuse"] = note;
                }
                out!("{}", serde_json::to_string_pretty(&value)?);
            }
        }
    } else {
        record_start_response_timings(&mut phase_timings_ms, command_started, response_started);
        let render_started = std::time::Instant::now();
        out!(
            "Started session {} — worktree {} on branch {}",
            session.id,
            session.worktree_path,
            session.branch
        );
        render_tab_rename(&tab_rename);
        let _scope_capture = capture_declared_scopes(
            &mut broker,
            session.id,
            Some(task.as_str()),
            &parsed.declared_scopes,
            false,
        )?;
        match recipe {
            Some(Ok(candidate)) => {
                out!(
                    "Semantic patch {:?} rewrote {} calls in {} files. Verification {}. Review {:?}",
                    candidate.recipe,
                    candidate.replacements,
                    candidate.files.len(),
                    candidate.gate_status,
                    candidate.patch_file,
                );
                if let Some(diagnostic) = candidate.gate_diagnostic {
                    out!("Warning: semantic patch verification unavailable ({diagnostic:?})");
                }
            }
            Some(Err(warning)) => out!("Warning: semantic patch unavailable ({warning:?})"),
            None => {}
        }
        render_start_base(&report.start_base);
        if let (Some(stack), Some(plan)) = (&stack, &stack_plan) {
            out!(
                "Stacked on session {} ({} at {}); its draft PR will target {}.{}",
                stack.parent_session_id,
                stack.parent_branch,
                short_commit(&stack.parent_tip),
                stack.base_branch,
                if plan.parent_pushed {
                    ""
                } else {
                    " The parent branch is not pushed at this tip yet: push the parent before `push --pr` here."
                }
            );
        }
        render_worktree_placement(&report.worktree_placement);
        render_guidance(&guidance);
        render_scratch(&scratch);
        render_planned_explicit_leases(&report.planned_explicit_leases);
        super::super::leases::render_lease_overlaps(&report.lease_overlaps);
        if let Some(check) = &planned_path_pr_overlaps {
            render_planned_path_pr_overlaps(check);
        }
        render_preparation_status(&report.preparation, false)?;
        if let Some(line) = broker.pr_overlap_heads_up(session) {
            out!("{line}");
        }
        render_duplicate_work(session.id, &broker.duplicate_work_for(session));
        if let Some(reason) = reuse_plan.suggestion_reason
            && !parsed.new_session
        {
            for candidate in &reuse_plan.suggestions {
                out!(
                    "suggestion: session {} ({}) looks like the same work ({}); {reason}, so a \
                     new session was created. To continue it instead: cd {} && aethyme broker \
                     start --reuse --task \"...\"",
                    candidate.session_id,
                    candidate.status.as_str(),
                    candidate.describe(),
                    crate::broker::shell_quote(&candidate.worktree_path)
                );
            }
        }
        // Transcript archiving on by default: while the first-run wait runs,
        // say so where a person starting work will read it.
        for line in crate::transcripts::start_notice_lines() {
            out!("{line}");
        }
        out!(
            "Worktree: cd {}",
            crate::broker::shell_quote(&session.worktree_path)
        );
        record_start_render_timings(&mut phase_timings_ms, render_started);
        out!(
            "Startup phase timings (ms): {}",
            serde_json::to_string(&phase_timings_ms)?
        );
    }
    Ok(())
}

/// The hint for a `start` run from inside another live session's worktree.
fn stack_on_hint(broker: &Broker) -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    let checkout = crate::GitRepo::discover(&cwd).ok()?;
    let root = checkout.root().to_string_lossy().into_owned();
    if std::path::Path::new(&root) == broker.main_root() {
        return None;
    }
    let session = broker.store_ref().session_for_worktree(&root).ok()??;
    (!session.status.is_closed()).then(|| {
        format!(
            "note: started from inside session {id}'s worktree; the new session starts from the \
             default branch. To build on session {id}'s unmerged work instead, start with \
             `--stack-on {id}`.",
            id = session.id
        )
    })
}
