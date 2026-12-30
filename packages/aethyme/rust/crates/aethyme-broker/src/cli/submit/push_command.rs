//! `broker push`.

use super::*;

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

pub(in super::super) fn run_push(parsed: Parsed) -> Result<(), UsageError> {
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
                    super::super::telemetry::set_outcome_reason(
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
    // For the next push: this one has already read the map it found.
    crate::main_graph::request_build(broker.main_root());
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
