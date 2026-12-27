//! `broker watch pr`.

use super::*;

pub(in super::super) fn render_pr_check_report(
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

pub(in super::super) fn run_pull_request_watch(parsed: Parsed) -> Result<(), UsageError> {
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

pub(in super::super) fn render_pull_request_watch(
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
