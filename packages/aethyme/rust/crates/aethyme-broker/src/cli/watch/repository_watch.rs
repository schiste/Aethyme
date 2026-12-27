//! `broker watch repo`.

use super::*;

/// `broker watch repo`: repository-wide pull request watches (#606).
pub(super) fn run_repository_watch(parsed: Parsed) -> Result<(), UsageError> {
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
