//! `broker watch`, `deliveries` and `pr check`: pull request watches and their delivery.

use super::*;

pub(super) fn render_pr_check_report(
    report: &crate::PrCheckReport,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(report)?);
        return Ok(());
    }

    match &report.pr {
        Some(pr) => {
            out!(
                "PR #{} -> {}: {}",
                pr.number,
                report.target_branch,
                pr.title
            );
            if let Some(url) = &pr.url {
                out!("URL: {url}");
            }
        }
        None => {
            out!("{}", report.decision.summary);
        }
    }
    out!("Marker: {}", report.marker.as_str());
    out!(
        "Activity: {}{}",
        if report.checked_activity {
            "checked"
        } else {
            "skipped"
        },
        if report.checked_activity {
            format!(
                " (new: {}, comments: {}, reviews: {}, failing checks: {})",
                if report.new_activity { "yes" } else { "no" },
                report.comments.len(),
                report.reviews.len(),
                report.failing_checks.len()
            )
        } else {
            String::new()
        }
    );
    out!("Decision: {}", report.decision.summary);
    out!(
        "Dispatch: {}{}",
        report.dispatch.status.as_str(),
        report
            .dispatch
            .session_id
            .map(|id| format!(" (session {id})"))
            .unwrap_or_default()
    );
    if let Some(path) = &report.prompt_path {
        out!("Prompt: {path}");
    }
    for command in &report.next_commands {
        out!("run: {command}");
    }
    Ok(())
}

/// Turn a missing flag into the refusal its handler gives.
fn require_flag(present: bool, message: impl Into<String>) -> Result<(), UsageError> {
    if present {
        Ok(())
    } else {
        Err(UsageError::Message(message.into()))
    }
}

/// The refusals of `broker watch pr <action>` that read only the parsed
/// arguments, in the order and with the messages its handler gives. They run
/// before the broker opens: a writable open runs startup maintenance, which a
/// refused command must not trigger.
fn validate_pull_request_watch_arguments(parsed: &Parsed, action: &str) -> Result<(), UsageError> {
    match action {
        "monitoring" => {
            let mode = parsed.positional.get(2).map(String::as_str);
            require_flag(
                mode.is_some(),
                "watch pr monitoring requires activate, deactivate, or status",
            )?;
            require_flag(
                parsed.session.is_some(),
                "watch pr monitoring requires --session <id>",
            )?;
            if let Some(other) =
                mode.filter(|mode| !matches!(*mode, "activate" | "deactivate" | "status"))
            {
                return Err(UsageError::Message(format!(
                    "unknown watch pr monitoring mode {other:?}; expected activate, deactivate, or status"
                )));
            }
        }
        "start" => {
            require_flag(
                parsed.session.is_some(),
                "watch pr start requires --session <id>",
            )?;
            require_flag(
                parsed.repository.is_some(),
                "watch pr start requires --repo <owner/name>",
            )?;
            require_flag(
                parsed.pr_number.is_some(),
                "watch pr start requires --pr <number>",
            )?;
            parse_pull_request_event_kinds(parsed.events.as_deref())?;
        }
        "list" | "tick" => {}
        "show" | "poll" | "batches" => require_flag(
            parsed.note_id.is_some(),
            format!("watch pr {action} requires --id <watch-id>"),
        )?,
        "ack" => {
            require_flag(
                parsed.note_id.is_some(),
                "watch pr ack requires --id <batch-id>",
            )?;
            require_flag(
                matches!(
                    parsed.outcome.as_deref(),
                    Some(
                        "addressed" | "stale" | "non-actionable" | "non_actionable" | "superseded"
                    )
                ),
                "watch pr ack requires --outcome addressed|stale|non-actionable|superseded",
            )?;
            require_flag(
                parsed.reason.is_some(),
                "watch pr ack requires --reason <text>",
            )?;
        }
        "pause" | "resume" | "stop" => require_flag(
            parsed.note_id.is_some(),
            format!("watch pr {action} requires --id <watch-id>"),
        )?,
        other => {
            return Err(UsageError::Message(format!(
                "unknown watch pr action {other:?} — expected start, list, show, poll, tick, batches, ack, pause, resume, or stop"
            )));
        }
    }
    Ok(())
}

/// The refusals of `broker watch repo <action>` that read only the parsed
/// arguments, with the messages its handler gives; run before the broker
/// opens, for the same reason as [`validate_pull_request_watch_arguments`].
fn validate_repository_watch_arguments(parsed: &Parsed, action: &str) -> Result<(), UsageError> {
    match action {
        "start" => {
            require_flag(
                parsed.session.is_some(),
                "watch repo start requires --session <id>",
            )?;
            require_flag(
                parsed.repository.is_some(),
                "watch repo start requires --repo <owner/name>",
            )?;
            if let Some(events) = parsed.events.as_deref() {
                events
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .try_for_each(|item| crate::RepositoryEventKind::parse(item).map(|_| ()))
                    .map_err(UsageError::Message)?;
            }
        }
        "list" => {}
        "show" | "events" | "pause" | "resume" | "stop" => require_flag(
            parsed.note_id.is_some(),
            format!("watch repo {action} requires --id <repo-watch-id>"),
        )?,
        other => {
            return Err(UsageError::Message(format!(
                "unknown watch repo action {other:?} — expected start, list, show, events, pause, resume, or stop"
            )));
        }
    }
    Ok(())
}

/// The refusals of `broker deliveries <action>` that read only the parsed
/// arguments, in the order and with the messages its handler gives; run before
/// the broker opens, for the same reason as
/// [`validate_pull_request_watch_arguments`].
fn validate_deliveries_arguments(parsed: &Parsed, action: &str) -> Result<(), UsageError> {
    match action {
        "dispatch" => require_flag(
            parsed.worker.is_some(),
            "deliveries dispatch requires --worker <id>",
        )?,
        "resolve-tab" => require_flag(
            parsed.session.is_some(),
            "deliveries resolve-tab requires --session <id>",
        )?,
        "subscribe" => {
            require_flag(
                parsed.adapter.is_some(),
                "deliveries subscribe requires --adapter <name>",
            )?;
            require_flag(
                parsed.target.is_some(),
                "deliveries subscribe requires --target <opaque-id>",
            )?;
            if parsed.repo_watch_id.is_some() {
                if parsed.watch_id.is_some() {
                    return Err(UsageError::Message(
                        "deliveries subscribe takes --watch <pr-watch-id> or --repo-watch <repo-watch-id>, not both".into(),
                    ));
                }
                crate::RepositoryDeliveryPolicy::parse(
                    parsed.policy.as_deref().unwrap_or("review"),
                )
                .map_err(UsageError::Message)?;
            } else {
                require_flag(
                    parsed.watch_id.is_some(),
                    "deliveries subscribe requires --watch <pr-watch-id> or --repo-watch <repo-watch-id>",
                )?;
                if parsed.policy.as_deref() == Some("review") {
                    return Err(UsageError::Message(
                        "--policy review applies to repository watches; use --repo-watch <id>, or review-and-push for a PR watch".into(),
                    ));
                }
                parse_delivery_policy(parsed.policy.as_deref())?;
            }
        }
        "list" => {}
        "claim" => {
            require_flag(
                parsed.adapter.is_some(),
                "deliveries claim requires --adapter <name>",
            )?;
            require_flag(
                parsed.worker.is_some(),
                "deliveries claim requires --worker <id>",
            )?;
        }
        "complete" => {
            require_flag(
                parsed.note_id.is_some(),
                "deliveries complete requires --id <delivery-id>",
            )?;
            require_flag(
                parsed.worker.is_some(),
                "deliveries complete requires --worker <id>",
            )?;
            require_flag(
                parsed.generation.is_some(),
                "deliveries complete requires --generation <n>",
            )?;
            require_flag(
                matches!(
                    parsed.outcome.as_deref(),
                    Some("delivered" | "retry" | "failed")
                ),
                "deliveries complete requires --outcome delivered|retry|failed",
            )?;
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown deliveries action {other:?} — expected subscribe, list, claim, or complete"
            )));
        }
    }
    Ok(())
}

pub(super) fn run_pull_request_watch(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.first().map(String::as_str) == Some("repo") {
        return run_repository_watch(parsed);
    }
    if parsed.positional.first().map(String::as_str) != Some("pr") {
        return Err(UsageError::Message(
            "watch requires `pr` or `repo` followed by an action, e.g. `watch pr start` or `watch repo start`"
                .into(),
        ));
    }
    let action = parsed
        .positional
        .get(1)
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message(
                "watch pr requires start, list, show, poll, tick, batches, ack, pause, resume, or stop"
                    .into(),
            )
        })?;
    if action == "service" {
        return run_service(&parsed);
    }
    validate_pull_request_watch_arguments(&parsed, action)?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match action {
        "monitoring" => {
            let mode = parsed
                .positional
                .get(2)
                .map(String::as_str)
                .ok_or_else(|| {
                    UsageError::Message(
                        "watch pr monitoring requires activate, deactivate, or status".into(),
                    )
                })?;
            let session_id = parsed.session.ok_or_else(|| {
                UsageError::Message("watch pr monitoring requires --session <id>".into())
            })?;
            // Proves the session exists before recording a flag against it.
            broker.store().session(session_id)?;
            let root = broker.main_root().to_path_buf();
            let io = |result: std::io::Result<()>| -> Result<(), UsageError> {
                result.map_err(|error| {
                    UsageError::Message(format!("cannot record PR monitoring state: {error}"))
                })
            };
            match mode {
                "activate" => io(crate::activate_pr_monitoring(&root, session_id))?,
                "deactivate" => io(crate::deactivate_pr_monitoring(&root, session_id))?,
                "status" => {}
                other => {
                    return Err(UsageError::Message(format!(
                        "unknown watch pr monitoring mode {other:?}; expected activate, deactivate, or status"
                    )));
                }
            }
            let active = crate::pr_monitoring_is_active(&root, session_id);
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "session_id": session_id,
                        "pr_monitoring_active": active,
                    }))?
                );
            } else if active {
                out!("session {session_id}: PR monitoring active");
            } else {
                out!("session {session_id}: PR monitoring off");
            }
        }
        "start" => {
            let session = parsed.session.ok_or_else(|| {
                UsageError::Message("watch pr start requires --session <id>".into())
            })?;
            let repository = parsed.repository.as_deref().ok_or_else(|| {
                UsageError::Message("watch pr start requires --repo <owner/name>".into())
            })?;
            let pr_number = parsed.pr_number.ok_or_else(|| {
                UsageError::Message("watch pr start requires --pr <number>".into())
            })?;
            let event_kinds = parse_pull_request_event_kinds(parsed.events.as_deref())?;
            let watch = broker.start_pull_request_watch(
                session,
                repository,
                pr_number,
                event_kinds,
                parsed
                    .seconds
                    .unwrap_or(crate::DEFAULT_PR_WATCH_INTERVAL_SECONDS),
                &crate::GithubCliPullRequestWatchProvider,
                now_ms(),
            )?;
            render_pull_request_watch(&watch, parsed.json)?;
        }
        "list" => {
            let watches = broker.pull_request_watches(parsed.all)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&watches)?);
            } else if watches.is_empty() {
                out!("No pull request watches.");
            } else {
                for watch in watches {
                    render_pull_request_watch(&watch, false)?;
                }
            }
        }
        "show" => {
            let id = parsed.note_id.ok_or_else(|| {
                UsageError::Message("watch pr show requires --id <watch-id>".into())
            })?;
            render_pull_request_watch(&broker.pull_request_watch(id)?, parsed.json)?;
        }
        "poll" => {
            let id = parsed.note_id.ok_or_else(|| {
                UsageError::Message("watch pr poll requires --id <watch-id>".into())
            })?;
            let report = broker.poll_pull_request_watch(
                id,
                &crate::GithubCliPullRequestWatchProvider,
                now_ms(),
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Watch {} polled {}#{} at {}: {} metadata item(s), {}.",
                    report.watch.id,
                    report.watch.display_repository,
                    report.watch.pr_number,
                    short_commit(&report.watch.head_sha),
                    report.activity_count,
                    if report.changed {
                        if report.new_activity_count > 0 {
                            "new activity batched"
                        } else {
                            "metadata changed"
                        }
                    } else {
                        "no change"
                    },
                );
            }
        }
        "tick" => {
            // One owner covers both provider passes; SQLite transactions alone
            // do not exclude a second poll while the first waits on GitHub.
            let _tick_claim = crate::file_lock::acquire_pr_watch_tick_lock(broker.main_root())?;
            let limit = parsed
                .limit
                .map(|limit| limit as usize)
                .unwrap_or(crate::DEFAULT_PR_SCHEDULER_LIMIT);
            let now = now_ms();
            let budget = crate::watch_tick_budget::WatchTickBudget::new();
            let pr_provider = budget.provider(crate::watch_tick_budget::Phase::PullRequests);
            let repository_provider =
                budget.provider(crate::watch_tick_budget::Phase::Repositories);
            let report = broker.tick_pull_request_watches(&pr_provider, now, limit)?;
            // Repository watches share the tick, so the one host scheduler that
            // already runs `watch pr tick` covers them too (#606).
            let repository = broker.tick_repository_watches(
                &repository_provider,
                &repository_provider,
                now,
                limit,
            )?;
            if let Err(error) = broker.warm_default_task_context() {
                eprintln!("Warning: default-branch navigation warmup deferred ({error:?})");
            }
            // The import/test/doc map of the default branch: a detached,
            // capacity-gated lane starts only when main moved; the tick itself
            // never waits on it.
            crate::main_graph::request_build(broker.main_root());
            let next_tick_at = broker
                .repository_watches(false)?
                .into_iter()
                .filter(|watch| watch.status == crate::RepositoryWatchStatus::Active)
                .map(|watch| watch.next_poll_at.unwrap_or(now))
                .chain(report.next_tick_at)
                .min();
            if parsed.json {
                let mut value = serde_json::to_value(&report)?;
                if let Some(object) = value.as_object_mut() {
                    object.insert("next_tick_at".into(), serde_json::to_value(next_tick_at)?);
                    object.insert(
                        "provider_budget".into(),
                        serde_json::to_value(budget.report())?,
                    );
                    object.insert(
                        "repository_watches".into(),
                        serde_json::to_value(&repository)?,
                    );
                }
                out!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                if repository.due_watch_count > 0 {
                    out!(
                        "Repository watch tick: {} due, {} polled, {} failed, {} new event(s), {} deferred.",
                        repository.due_watch_count,
                        repository.polled_watch_count,
                        repository.failed_watch_count,
                        repository.event_count,
                        repository.deferred_watch_count,
                    );
                }
                out!(
                    "PR scheduler tick: {} due, {} polled, {} failed, {} deferred.",
                    report.due_watch_count,
                    report.successful_watch_count,
                    report.failed_watch_count,
                    report.deferred_watch_count,
                );
                if let Some(retry_at) = report.rate_limit_until {
                    out!("Provider rate limit: retry no earlier than {retry_at}.");
                }
                let provider_budget = budget.report();
                out!(
                    "Provider budget: {}/{} calls; PR and repository work each allow {} calls; deferred work retries on its next due tick.",
                    provider_budget.calls,
                    provider_budget.max_calls,
                    provider_budget.max_calls_per_phase
                );
                match next_tick_at {
                    Some(next) => out!("Next due tick: {next}."),
                    None => out!("Next due tick: none."),
                }
            }
        }
        "batches" => {
            let watch_id = parsed.note_id.ok_or_else(|| {
                UsageError::Message("watch pr batches requires --id <watch-id>".into())
            })?;
            let batches = broker.pull_request_activity_batches(watch_id, parsed.all)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&batches)?);
            } else if batches.is_empty() {
                out!("No pull request activity batches.");
            } else {
                for batch in batches {
                    out!(
                        "Batch {}: watch {}, {} metadata item(s), {} at {}",
                        batch.id,
                        batch.watch_id,
                        batch.activities.len(),
                        batch.status.as_str(),
                        short_commit(&batch.head_sha),
                    );
                }
            }
        }
        "ack" => {
            let batch_id = parsed.note_id.ok_or_else(|| {
                UsageError::Message("watch pr ack requires --id <batch-id>".into())
            })?;
            let outcome = match parsed.outcome.as_deref() {
                Some("addressed") => crate::PullRequestBatchAckOutcome::Addressed,
                Some("stale") => crate::PullRequestBatchAckOutcome::Stale,
                Some("non-actionable" | "non_actionable") => {
                    crate::PullRequestBatchAckOutcome::NonActionable
                }
                Some("superseded") => crate::PullRequestBatchAckOutcome::Superseded,
                _ => {
                    return Err(UsageError::Message(
                        "watch pr ack requires --outcome addressed|stale|non-actionable|superseded"
                            .into(),
                    ));
                }
            };
            let reason = parsed.reason.as_deref().ok_or_else(|| {
                UsageError::Message("watch pr ack requires --reason <text>".into())
            })?;
            let batch = broker.acknowledge_pull_request_activity_batch(
                batch_id,
                outcome,
                reason,
                now_ms(),
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&batch)?);
            } else {
                out!("Batch {} acknowledged as {}.", batch.id, outcome.as_str());
            }
        }
        "pause" | "resume" | "stop" => {
            let id = parsed.note_id.ok_or_else(|| {
                UsageError::Message(format!("watch pr {action} requires --id <watch-id>"))
            })?;
            let status = match action {
                "pause" => crate::PullRequestWatchStatus::Paused,
                "resume" => crate::PullRequestWatchStatus::Active,
                "stop" => crate::PullRequestWatchStatus::Stopped,
                _ => unreachable!(),
            };
            let watch = broker.set_pull_request_watch_status(id, status, now_ms())?;
            render_pull_request_watch(&watch, parsed.json)?;
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown watch pr action {other:?} — expected start, list, show, poll, tick, batches, ack, pause, resume, or stop"
            )));
        }
    }
    Ok(())
}

pub(super) fn run_deliveries(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message("deliveries requires subscribe, list, claim, or complete".into())
        })?;
    validate_deliveries_arguments(&parsed, action)?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match action {
        "dispatch" => {
            let adapter = parsed.adapter.as_deref().unwrap_or("chau7");
            let worker = parsed.worker.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries dispatch requires --worker <id>".into())
            })?;
            let seconds = parsed.seconds.unwrap_or(120);
            let claim = broker.claim_next_delivery(adapter, worker, seconds, now_ms())?;
            let claimed = match claim.delivery {
                Some(envelope) => Some(ClaimedDelivery::from_pull_request(envelope)),
                None => broker
                    .claim_next_repository_delivery(adapter, worker, seconds, now_ms())?
                    .map(ClaimedDelivery::from_repository),
            };
            let Some(envelope) = claimed else {
                mark_idle_delivery_poll();
                if parsed.json {
                    out!("{}", serde_json::json!({"claimed": false}));
                } else {
                    out!("no delivery pending for adapter {adapter}");
                }
                return Ok(());
            };
            let session = broker.store().session(envelope.session_id)?;
            let raw = match parsed.tabs_file.as_deref() {
                Some(path) => std::fs::read_to_string(path).map_err(|error| {
                    UsageError::Message(format!("cannot read {}: {error}", path.display()))
                })?,
                None => {
                    use std::io::Read;
                    let mut buffer = String::new();
                    std::io::stdin()
                        .read_to_string(&mut buffer)
                        .map_err(|error| {
                            UsageError::Message(format!("cannot read tabs from stdin: {error}"))
                        })?;
                    buffer
                }
            };
            let tabs: Vec<crate::Chau7Tab> = serde_json::from_str(&raw).map_err(|error| {
                UsageError::Message(format!(
                    "tab snapshot is not a Chau7 tab_list array: {error}"
                ))
            })?;
            let action = crate::dispatch_action(
                &tabs,
                &session.worktree_path,
                &session.branch,
                &envelope.prompt,
            );
            let resolved_tab_id = match &action {
                crate::Chau7DispatchAction::Send { tab_id, .. }
                | crate::Chau7DispatchAction::Defer { tab_id, .. } => Some(tab_id.as_str()),
                crate::Chau7DispatchAction::Abandon { .. } => None,
            };
            if let Some(tab) =
                resolved_tab_id.and_then(|tab_id| tabs.iter().find(|tab| tab.tab_id == tab_id))
            {
                broker
                    .store()
                    .update_session_context(session.id, &tab.session_context())?;
            }
            // Deferral and abandonment are terminal for this claim, so the
            // broker completes them. A send stays open: only the caller knows
            // whether the transport actually landed.
            match &action {
                crate::Chau7DispatchAction::Defer { why, .. } => {
                    complete_any_delivery(
                        &mut broker,
                        envelope.id,
                        worker,
                        envelope.generation,
                        crate::DeliveryCompletion::Retry,
                        Some("tab_not_ready"),
                    )?;
                    if !parsed.json {
                        out!("deferred delivery {}: {why}", envelope.id);
                    }
                }
                crate::Chau7DispatchAction::Abandon { why } => {
                    complete_any_delivery(
                        &mut broker,
                        envelope.id,
                        worker,
                        envelope.generation,
                        crate::DeliveryCompletion::Failed,
                        Some("tab_unresolvable"),
                    )?;
                    if !parsed.json {
                        out!("abandoned delivery {}: {why}", envelope.id);
                    }
                }
                crate::Chau7DispatchAction::Send { tab_id, .. } => {
                    if !parsed.json {
                        out!("send delivery {} to {tab_id}", envelope.id);
                        out!(
                            "  complete with: aethyme broker advanced deliveries complete --id {} --worker {} --generation {} --outcome delivered",
                            envelope.id,
                            crate::broker::shell_quote(worker),
                            envelope.generation
                        );
                    }
                }
            }
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "claimed": true,
                        "delivery_id": envelope.id,
                        "generation": envelope.generation,
                        "session_id": envelope.session_id,
                        "source": envelope.source,
                        "action": action,
                    }))?
                );
            }
        }
        "resolve-tab" => {
            let session_id = parsed.session.ok_or_else(|| {
                UsageError::Message("deliveries resolve-tab requires --session <id>".into())
            })?;
            let session = broker.store().session(session_id)?;
            let raw = match parsed.tabs_file.as_deref() {
                Some(path) => std::fs::read_to_string(path).map_err(|error| {
                    UsageError::Message(format!("cannot read {}: {error}", path.display()))
                })?,
                None => {
                    use std::io::Read;
                    let mut buffer = String::new();
                    std::io::stdin()
                        .read_to_string(&mut buffer)
                        .map_err(|error| {
                            UsageError::Message(format!("cannot read tabs from stdin: {error}"))
                        })?;
                    buffer
                }
            };
            let tabs: Vec<crate::Chau7Tab> = serde_json::from_str(&raw).map_err(|error| {
                UsageError::Message(format!(
                    "tab snapshot is not a Chau7 tab_list array: {error}"
                ))
            })?;
            let outcome =
                crate::resolve_session_tab(&tabs, &session.worktree_path, &session.branch);
            if let Ok(resolution) = &outcome
                && let Some(tab) = tabs.iter().find(|tab| tab.tab_id == resolution.tab_id)
            {
                broker
                    .store()
                    .update_session_context(session.id, &tab.session_context())?;
            }
            if parsed.json {
                let body = match &outcome {
                    Ok(resolution) => serde_json::json!({"resolved": resolution}),
                    Err(refusal) => serde_json::json!({"refused": refusal}),
                };
                out!("{}", serde_json::to_string_pretty(&body)?);
            } else {
                match &outcome {
                    Ok(resolution) => out!(
                        "session {} -> {} ({:?}{})",
                        session_id,
                        resolution.tab_id,
                        resolution.readiness,
                        if resolution.mcp_controlled {
                            ", mcp-controlled"
                        } else {
                            ""
                        }
                    ),
                    Err(refusal) => out!("refused: {refusal:?}"),
                }
            }
            if outcome.is_err() {
                std::process::exit(2);
            }
        }
        "subscribe" => {
            let adapter = parsed.adapter.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries subscribe requires --adapter <name>".into())
            })?;
            let target = parsed.target.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries subscribe requires --target <opaque-id>".into())
            })?;
            if let Some(repo_watch_id) = parsed.repo_watch_id {
                if parsed.watch_id.is_some() {
                    return Err(UsageError::Message(
                        "deliveries subscribe takes --watch <pr-watch-id> or --repo-watch <repo-watch-id>, not both".into(),
                    ));
                }
                let policy = crate::RepositoryDeliveryPolicy::parse(
                    parsed.policy.as_deref().unwrap_or("review"),
                )
                .map_err(UsageError::Message)?;
                let subscription = broker.subscribe_repository_delivery(
                    repo_watch_id,
                    adapter,
                    target,
                    policy,
                    now_ms(),
                )?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&subscription)?);
                } else {
                    out!(
                        "Repository delivery subscription {}: repository watch {}, adapter {}, target {}, policy {}.",
                        subscription.id,
                        subscription.repository_watch_id,
                        subscription.adapter,
                        subscription.target,
                        subscription.policy.as_str(),
                    );
                }
                return Ok(());
            }
            let watch_id = parsed.watch_id.ok_or_else(|| {
                UsageError::Message(
                    "deliveries subscribe requires --watch <pr-watch-id> or --repo-watch <repo-watch-id>".into(),
                )
            })?;
            if parsed.policy.as_deref() == Some("review") {
                return Err(UsageError::Message(
                    "--policy review applies to repository watches; use --repo-watch <id>, or review-and-push for a PR watch".into(),
                ));
            }
            let policy = parse_delivery_policy(parsed.policy.as_deref())?;
            let subscription = broker.subscribe_pull_request_delivery(
                watch_id,
                adapter,
                target,
                policy,
                now_ms(),
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&subscription)?);
            } else {
                out!(
                    "Delivery subscription {}: watch {}, adapter {}, target {}, policy {}.",
                    subscription.id,
                    subscription.watch_id,
                    subscription.adapter,
                    subscription.target,
                    subscription.policy.as_str(),
                );
            }
        }
        "list" => {
            let items = broker.delivery_outbox(parsed.adapter.as_deref(), parsed.all)?;
            let repository_items =
                broker.repository_delivery_outbox(parsed.adapter.as_deref(), parsed.all)?;
            if parsed.json {
                // One array: pull-request items carry `batch_id`, repository
                // items carry `source: "repository"` and `event_id`.
                let mut values = Vec::with_capacity(items.len() + repository_items.len());
                for item in &items {
                    values.push(serde_json::to_value(item)?);
                }
                for item in &repository_items {
                    values.push(serde_json::to_value(item)?);
                }
                out!("{}", serde_json::to_string_pretty(&values)?);
            } else if items.is_empty() && repository_items.is_empty() {
                out!("No delivery outbox items.");
            } else {
                for item in items {
                    out!(
                        "Delivery {}: batch {}, subscription {}, {}, generation {}, attempts {}",
                        item.id,
                        item.batch_id,
                        item.subscription_id,
                        item.status.as_str(),
                        item.generation,
                        item.attempt_count,
                    );
                }
                for item in repository_items {
                    out!(
                        "Delivery {}: repository event {}, subscription {}, {}, generation {}, attempts {}",
                        item.id,
                        item.event_id,
                        item.subscription_id,
                        item.status.as_str(),
                        item.generation,
                        item.attempt_count,
                    );
                }
            }
        }
        "claim" => {
            let adapter = parsed.adapter.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries claim requires --adapter <name>".into())
            })?;
            let worker = parsed.worker.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries claim requires --worker <id>".into())
            })?;
            let report = broker.claim_next_delivery(
                adapter,
                worker,
                parsed
                    .seconds
                    .unwrap_or(crate::DEFAULT_DELIVERY_CLAIM_SECONDS),
                now_ms(),
            )?;
            if report.delivery.is_none() {
                let repository = broker.claim_next_repository_delivery(
                    adapter,
                    worker,
                    parsed
                        .seconds
                        .unwrap_or(crate::DEFAULT_DELIVERY_CLAIM_SECONDS),
                    now_ms(),
                )?;
                if let Some(delivery) = repository {
                    if parsed.json {
                        out!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "schema_version": report.schema_version,
                                "claimed": true,
                                "delivery": delivery,
                            }))?
                        );
                    } else {
                        out!(
                            "Claimed delivery {} generation {} for {}. Use --json to read its structured envelope and prompt.",
                            delivery.item.id,
                            delivery.item.generation,
                            delivery.subscription.target,
                        );
                    }
                    return Ok(());
                }
                mark_idle_delivery_poll();
            }
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else if let Some(delivery) = report.delivery {
                out!(
                    "Claimed delivery {} generation {} for {}. Use --json to read its structured envelope and prompt.",
                    delivery.item.id,
                    delivery.item.generation,
                    delivery.subscription.target,
                );
            } else {
                out!("No pending delivery for adapter {adapter}.");
            }
        }
        "complete" => {
            let id = parsed.note_id.ok_or_else(|| {
                UsageError::Message("deliveries complete requires --id <delivery-id>".into())
            })?;
            let worker = parsed.worker.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries complete requires --worker <id>".into())
            })?;
            let generation = parsed.generation.ok_or_else(|| {
                UsageError::Message("deliveries complete requires --generation <n>".into())
            })?;
            let completion = match parsed.outcome.as_deref() {
                Some("delivered") => crate::DeliveryCompletion::Delivered,
                Some("retry") => crate::DeliveryCompletion::Retry,
                Some("failed") => crate::DeliveryCompletion::Failed,
                _ => {
                    return Err(UsageError::Message(
                        "deliveries complete requires --outcome delivered|retry|failed".into(),
                    ));
                }
            };
            if crate::is_repository_delivery_id(id) {
                let item = broker.complete_repository_delivery(
                    id,
                    worker,
                    generation,
                    completion,
                    parsed.error_code.as_deref(),
                    now_ms(),
                )?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&item)?);
                } else {
                    out!("Delivery {} is {}.", item.id, item.status.as_str());
                }
                return Ok(());
            }
            let item = broker.complete_delivery(
                id,
                worker,
                generation,
                completion,
                parsed.error_code.as_deref(),
                now_ms(),
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&item)?);
            } else {
                out!("Delivery {} is {}.", item.id, item.status.as_str());
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown deliveries action {other:?} — expected subscribe, list, claim, or complete"
            )));
        }
    }
    Ok(())
}

/// A claimed delivery from either outbox, reduced to what dispatch needs.
struct ClaimedDelivery {
    id: i64,
    generation: i64,
    session_id: i64,
    source: &'static str,
    prompt: String,
}

impl ClaimedDelivery {
    fn from_pull_request(envelope: crate::DeliveryEnvelope) -> Self {
        Self {
            id: envelope.item.id,
            generation: envelope.item.generation,
            session_id: envelope.watch.session_id,
            source: "pull_request",
            prompt: envelope.prompt,
        }
    }

    fn from_repository(envelope: crate::RepositoryDeliveryEnvelope) -> Self {
        Self {
            id: envelope.item.id,
            generation: envelope.item.generation,
            session_id: envelope.watch.session_id,
            source: "repository",
            prompt: envelope.prompt,
        }
    }
}

fn complete_any_delivery(
    broker: &mut crate::Broker,
    id: i64,
    worker: &str,
    generation: i64,
    completion: crate::DeliveryCompletion,
    error_code: Option<&str>,
) -> Result<(), UsageError> {
    if crate::is_repository_delivery_id(id) {
        broker.complete_repository_delivery(
            id,
            worker,
            generation,
            completion,
            error_code,
            now_ms(),
        )?;
    } else {
        broker.complete_delivery(id, worker, generation, completion, error_code, now_ms())?;
    }
    Ok(())
}

/// `broker watch repo`: repository-wide pull request watches (#606).
fn run_repository_watch(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .get(1)
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message(
                "watch repo requires start, list, show, events, pause, resume, or stop".into(),
            )
        })?;
    validate_repository_watch_arguments(&parsed, action)?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let require_id = |action: &str| {
        parsed.note_id.ok_or_else(|| {
            UsageError::Message(format!("watch repo {action} requires --id <repo-watch-id>"))
        })
    };
    match action {
        "start" => {
            let session = parsed.session.ok_or_else(|| {
                UsageError::Message("watch repo start requires --session <id>".into())
            })?;
            let repository = parsed.repository.as_deref().ok_or_else(|| {
                UsageError::Message("watch repo start requires --repo <owner/name>".into())
            })?;
            let mut options = crate::RepositoryWatchOptions {
                include_drafts: parsed.include_drafts,
                include_existing: parsed.include_existing,
                auto_watch: parsed.auto_watch,
                poll_interval_seconds: parsed
                    .seconds
                    .unwrap_or(crate::DEFAULT_PR_WATCH_INTERVAL_SECONDS),
                ..Default::default()
            };
            if let Some(events) = parsed.events.as_deref() {
                options.event_kinds = events
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(crate::RepositoryEventKind::parse)
                    .collect::<Result<_, _>>()
                    .map_err(UsageError::Message)?;
            }
            if let Some(authors) = parsed.exclude_authors.as_deref() {
                options.exclude_authors = authors
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            let watch = broker.start_repository_watch(
                session,
                repository,
                &options,
                &crate::GithubCliRepositoryWatchProvider,
                now_ms(),
            )?;
            render_repository_watch(&watch, parsed.json)?;
        }
        "list" => {
            let watches = broker.repository_watches(parsed.all)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&watches)?);
            } else if watches.is_empty() {
                out!("No repository watches.");
            } else {
                for watch in watches {
                    render_repository_watch(&watch, false)?;
                }
            }
        }
        "show" => {
            let watch = broker.repository_watch(require_id("show")?)?;
            render_repository_watch(&watch, parsed.json)?;
        }
        "events" => {
            let events = broker.repository_watch_events(require_id("events")?)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&events)?);
            } else if events.is_empty() {
                out!("No repository watch events.");
            } else {
                for event in events {
                    out!(
                        "Event {}: PR #{} {} at {}",
                        event.id,
                        event.pr_number,
                        event.kind.as_str(),
                        short_commit(&event.head_sha),
                    );
                }
            }
        }
        "pause" | "resume" | "stop" => {
            let id = require_id(action)?;
            let status = match action {
                "pause" => crate::RepositoryWatchStatus::Paused,
                "resume" => crate::RepositoryWatchStatus::Active,
                _ => crate::RepositoryWatchStatus::Stopped,
            };
            let watch = broker.set_repository_watch_status(id, status, now_ms())?;
            render_repository_watch(&watch, parsed.json)?;
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown watch repo action {other:?} — expected start, list, show, events, pause, resume, or stop"
            )));
        }
    }
    Ok(())
}

fn render_repository_watch(watch: &crate::RepositoryWatch, json: bool) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(watch)?);
    } else {
        out!(
            "Repository watch {}: {} {} (session {}, every {}s{}{})",
            watch.id,
            watch.display_repository,
            watch.status.as_str(),
            watch.session_id,
            watch.poll_interval_seconds,
            if watch.include_drafts { ", drafts" } else { "" },
            if watch.auto_watch { ", auto-watch" } else { "" },
        );
    }
    Ok(())
}

pub(super) fn parse_delivery_policy(
    value: Option<&str>,
) -> Result<crate::DeliveryPolicy, UsageError> {
    match value.unwrap_or("notify") {
        "notify" => Ok(crate::DeliveryPolicy::Notify),
        "resume" => Ok(crate::DeliveryPolicy::Resume),
        "review-and-push" | "review_and_push" => Ok(crate::DeliveryPolicy::ReviewAndPush),
        value => Err(UsageError::Message(format!(
            "unknown delivery policy {value:?}; expected notify, resume, or review-and-push"
        ))),
    }
}

pub(super) fn parse_pull_request_event_kinds(
    value: Option<&str>,
) -> Result<Vec<crate::PullRequestActivityKind>, UsageError> {
    let value = value.unwrap_or("comments,reviews,checks");
    let mut kinds = Vec::new();
    for item in value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        let kind = match item {
            "comment" | "comments" => crate::PullRequestActivityKind::Comment,
            "review" | "reviews" => crate::PullRequestActivityKind::Review,
            "check" | "checks" => crate::PullRequestActivityKind::Check,
            _ => {
                return Err(UsageError::Message(format!(
                    "unknown pull request event kind {item:?}; expected comments, reviews, or checks"
                )));
            }
        };
        kinds.push(kind);
    }
    if kinds.is_empty() {
        return Err(UsageError::Message(
            "--events must select comments, reviews, or checks".into(),
        ));
    }
    kinds.sort();
    kinds.dedup();
    Ok(kinds)
}

pub(super) fn render_pull_request_watch(
    watch: &crate::PullRequestWatch,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(watch)?);
    } else {
        out!(
            "Watch {}: {}#{} {} at {} (session {}, every {}s)",
            watch.id,
            watch.display_repository,
            watch.pr_number,
            watch.status.as_str(),
            short_commit(&watch.head_sha),
            watch.session_id,
            watch.poll_interval_seconds,
        );
    }
    Ok(())
}

/// `broker pr`.
pub(super) fn run_pr(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or(UsageError::Message("pr requires an action: check".into()))?;
    match action {
        "check" => {
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report = broker.pr_check(crate::PrCheckOptions {
                target_branch: parsed.target.unwrap_or_else(|| "production".into()),
                pr_number: parsed.pr_number,
                agent_name: parsed.agent.unwrap_or_else(|| "Push2prod".into()),
                dispatch: parsed.dispatch,
                agent_command: parsed.cmd,
                now_ms: now_ms(),
            })?;
            render_pr_check_report(&report, parsed.json)?;
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown pr action {other:?} — expected check"
            )));
        }
    }
    Ok(())
}

// Validate the entire request before opening even a read-only broker snapshot.
fn run_service(parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() == 3
        && matches!(
            parsed.positional[2].as_str(),
            "activate" | "deactivate" | "status"
        )
    {
        return run_service_control(parsed);
    }
    if parsed.positional.len() != 3 || !matches!(parsed.positional[2].as_str(), "plan" | "install")
    {
        return Err(UsageError::Message(
            "watch pr service requires plan or install --broker-bin <absolute-router>, or activate, deactivate, status".into(),
        ));
    }
    let binary = parsed
        .broker_bin
        .as_deref()
        .filter(|p| p.is_absolute())
        .ok_or_else(|| {
            UsageError::Message("service plan requires --broker-bin <absolute-router>".into())
        })?;
    let seconds = parsed.seconds.unwrap_or(300);
    if !(120..=3600).contains(&seconds) {
        return Err(UsageError::Message(
            "service interval must be 120..3600 seconds".into(),
        ));
    }
    let installing = parsed.positional[2] == "install";
    if installing {
        if parsed.confirm.as_deref().is_none_or(|value| {
            value.len() != 64
                || !value
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        }) {
            return Err(UsageError::Message(
                "service install requires --confirm <exact-plan-digest>".into(),
            ));
        }
        if parsed.read_only_snapshot {
            return Err(read_only_refusal(
                parsed,
                "service installation",
                "broker advanced watch pr service plan --broker-bin <absolute-router> --json",
            ));
        }
        #[cfg(not(target_os = "macos"))]
        return Err(UsageError::Message(
            "service installation is available on macOS only".into(),
        ));
    }
    #[cfg(unix)]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
            UsageError::Message("service planning requires an absolute HOME".into())
        })?;
        if !home.is_absolute() || !home.is_dir() {
            return Err(UsageError::Message(
                "service planning requires an existing absolute HOME directory".into(),
            ));
        }
        let mut broker = open_broker(true)?;
        let uuid = broker.store().binding_scope.as_ref()
            .and_then(|scope| scope.repository_uuid.clone())
            .ok_or_else(|| UsageError::Message("service planning requires an existing repository UUID; complete broker repository binding first".into()))?;
        // Read-only identity lookup: this command never creates a UUID or a service.
        // SAFETY: geteuid has no pointer arguments and only reads the effective uid.
        let uid = unsafe { libc::geteuid() };
        let plan = crate::pr_watch_service::Plan::new(
            broker.main_root(),
            &uuid,
            &home,
            binary,
            Path::new("/usr/bin/python3"),
            seconds,
            uid,
        )?;
        #[cfg(target_os = "macos")]
        if installing {
            let confirmation = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message("service installation confirmation disappeared".into())
            })?;
            let created = crate::pr_watch_service_install::install(&plan, confirmation)?;
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "schema": "aethyme.pr-watch-service-install/v1",
                        "plan_digest": plan.digest, "created_files": created,
                        "activation_performed": false, "scheduler_state": "not_observed",
                    }))?
                );
            } else {
                out!(
                    "Service files installed: {} created; plan {}",
                    created.len(),
                    plan.digest
                );
                out!("No activation performed; scheduler state not observed.");
            }
            return Ok(());
        }
        if parsed.json {
            out!("{}", serde_json::to_string_pretty(&plan)?);
        } else {
            out!("macOS PR-watch service plan: {}", plan.digest);
            out!("Repository: {}", plan.repository.display());
            out!("Unit: {}", plan.unit_path.display());
            out!("Helpers: {}", plan.directory.display());
            out!("Interval: {} seconds", plan.interval_seconds);
            out!(
                "Plan only: use explicit install with this digest to create files. Use explicit activate with the installed digest to load the service."
            );
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let (_binary, _seconds) = (binary, seconds);
        Err(UsageError::Message(
            "macOS service planning requires a Unix host".into(),
        ))
    }
}

fn run_service_control(parsed: &Parsed) -> Result<(), UsageError> {
    let action = parsed.positional[2].as_str();
    if action != "status"
        && parsed.confirm.as_deref().is_none_or(|value| {
            value.len() != 64
                || !value
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })
    {
        return Err(UsageError::Message(
            "service control requires --confirm <installed-plan-digest>".into(),
        ));
    }
    if action != "status" && parsed.read_only_snapshot {
        return Err(read_only_refusal(
            parsed,
            "service control",
            "broker advanced watch pr service status --json",
        ));
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| UsageError::Message("service control requires absolute HOME".into()))?;
        let mut broker = open_broker(true)?;
        let uuid = broker
            .store()
            .binding_scope
            .as_ref()
            .and_then(|scope| scope.repository_uuid.clone())
            .ok_or_else(|| {
                UsageError::Message("service control requires existing repository identity".into())
            })?;
        let report = crate::pr_watch_service_install::lifecycle::control(
            &home,
            &uuid,
            action,
            parsed.confirm.as_deref(),
        )?;
        out!("{}", serde_json::to_string_pretty(&report)?);
        if report["operation_result"] != "acknowledged" {
            return Err(UsageError::Message(
                "service control not acknowledged; inspect status before another mutation".into(),
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    Err(UsageError::Message(
        "service control is available on macOS only".into(),
    ))
}
