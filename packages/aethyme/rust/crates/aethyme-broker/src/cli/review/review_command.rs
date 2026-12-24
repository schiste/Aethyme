//! `broker review` and its text report.

use super::*;

pub(in super::super) fn run_review(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message(
                "review requires plan, run, ledger, state, waive, register, show, request, unlock, reassign, or abandon"
                    .into(),
            )
        })?;
    if parsed.positional.len() != 1 {
        return Err(UsageError::Message(format!(
            "review {action} accepts no positional arguments"
        )));
    }
    // `plan` is the only review action that is about a change rather than a
    // session: it answers "what would this repository do about this diff", and
    // it performs nothing, so it neither needs nor should require a session.
    if action == "plan" {
        return run_review_plan(parsed);
    }
    // Needs neither a session nor a broker store: a CI checkout can run it.
    if action == "boundary-check" {
        return super::super::boundary_check::run_review_boundary_check(parsed);
    }
    if action == "run" {
        let report = run_review_run(parsed)?;
        return print_json(&report);
    }
    // A sweep over every open pull request, which is `run` repeated. It takes
    // its own `--session` check rather than the shared one below because
    // `--dry-run` must stay usable without one, exactly as it is for `run`.
    if action == "tick" {
        return run_review_tick(parsed);
    }
    // `ledger` and `state` are about the router's ledger rather than a
    // session's review lifecycle, so they take a repository instead of the
    // `--session` every action below requires. `ledger` reads and `state` is
    // written by whoever performed the review, which is never this broker.
    if action == "ledger" {
        return run_review_ledger(parsed);
    }
    if action == "state" {
        return run_review_state(parsed);
    }
    // Beside `state` rather than below: a waiver is about a pull request, not
    // about a session, so requiring `--session` would tie a decision about a
    // commit to the lifetime of a worktree.
    if action == "waive" {
        return run_review_waive(parsed);
    }
    let session_id = parsed
        .session
        .ok_or_else(|| UsageError::Message(format!("review {action} requires --session <id>")))?;
    match action {
        "register" => {
            let repository = parsed.repository.as_deref().ok_or_else(|| {
                UsageError::Message(
                    "review register requires --session <id> --repo <owner/name> --pr <number>"
                        .into(),
                )
            })?;
            let pr_number = parsed.pr_number.ok_or_else(|| {
                UsageError::Message(
                    "review register requires --session <id> --repo <owner/name> --pr <number>"
                        .into(),
                )
            })?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let policy = crate::ReviewPolicy::load(broker.main_root())?;
            let session = broker.store().session(session_id)?;
            let snapshot = crate::load_review_provider_snapshot(
                Path::new(&session.worktree_path),
                repository,
                pr_number,
                &policy,
            )?;
            let report =
                broker.register_review_lifecycle(session_id, repository, &snapshot, now_ms())?;
            render_review_report(&report, parsed.json)?;
        }
        "show" => {
            let mut broker = open_broker(true)?;
            let lifecycle = broker
                .store()
                .review_lifecycle_for_session(session_id)?
                .ok_or(crate::BrokerError::ReviewLifecycleNotFound(session_id))?;
            let policy = crate::ReviewPolicy::load(broker.main_root())?;
            let report = crate::ReviewLifecycleReport {
                next_action: review_next_action(&lifecycle),
                policy,
                lifecycle,
                changed: false,
                operation_id: None,
                non_blocking_feedback: true,
            };
            render_review_report(&report, parsed.json)?;
        }
        "request" | "unlock" => {
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let lifecycle = broker
                .store()
                .review_lifecycle_for_session(session_id)?
                .ok_or(crate::BrokerError::ReviewLifecycleNotFound(session_id))?;
            let session = broker.store().session(session_id)?;
            if session.status.is_closed() {
                return Err(UsageError::Message(format!(
                    "session {session_id} is closed; `review show` remains available for diagnostics, but review mutations require `aethyme broker advanced review reassign --session {session_id} --to-session <live-id> --reason <text>` or `aethyme broker advanced review abandon --session {session_id} --reason <text>`"
                )));
            }
            let policy = crate::ReviewPolicy::load(broker.main_root())?;
            let repository = lifecycle
                .repository
                .strip_prefix("github.com/")
                .unwrap_or(&lifecycle.repository);
            let snapshot = crate::load_review_provider_snapshot(
                Path::new(&session.worktree_path),
                repository,
                lifecycle.pr_number,
                &policy,
            )?;
            let report = if action == "request" {
                broker.request_review(session_id, &snapshot, now_ms())?
            } else {
                broker.unlock_review_validation(session_id, &snapshot, now_ms())?
            };
            render_review_report(&report, parsed.json)?;
        }
        "reassign" => {
            let to_session_id = parsed.to_session.ok_or_else(|| {
                UsageError::Message(
                    "review reassign requires --session <closed-id> --to-session <live-id> --reason <text>"
                        .into(),
                )
            })?;
            let reason = parsed.reason.as_deref().ok_or_else(|| {
                UsageError::Message(
                    "review reassign requires --session <closed-id> --to-session <live-id> --reason <text>"
                        .into(),
                )
            })?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report =
                broker.reassign_review_lifecycle(session_id, to_session_id, reason, now_ms())?;
            render_review_report(&report, parsed.json)?;
        }
        "abandon" => {
            let reason = parsed.reason.as_deref().ok_or_else(|| {
                UsageError::Message("review abandon requires --session <id> --reason <text>".into())
            })?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report = broker.abandon_review_lifecycle(session_id, reason, now_ms())?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Review lifecycle {} abandoned; {}",
                    report.lifecycle.id,
                    report.next_action
                );
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown review action {other:?}; expected plan, run, ledger, state, register, show, request, unlock, reassign, or abandon"
            )));
        }
    }
    Ok(())
}

pub(in super::super) fn render_review_report(
    report: &crate::ReviewLifecycleReport,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(report)?);
    } else {
        out!(
            "Review lifecycle {}: {}{}",
            report.lifecycle.id,
            report.lifecycle.state.as_str(),
            if report.changed { " (advanced)" } else { "" }
        );
        out!(
            "  session/queue: {} / {}",
            report.lifecycle.session_id,
            report
                .lifecycle
                .queue_entry_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "not yet verified".into())
        );
        out!(
            "  repository/PR: {} / #{}",
            report.lifecycle.repository,
            report.lifecycle.pr_number
        );
        out!("  commit: {}", report.lifecycle.commit_sha);
        if let Some(operation_id) = report.operation_id {
            out!("  coordinated operation: {operation_id}");
        }
        out!("  next: {}", report.next_action);
    }
    Ok(())
}

pub(in super::super) fn review_next_action(lifecycle: &crate::ReviewLifecycle) -> String {
    match lifecycle.state {
        crate::ReviewLifecycleState::DraftOpened => {
            format!("aethyme broker submit --session {}", lifecycle.session_id)
        }
        crate::ReviewLifecycleState::LocalSubmissionVerified
        | crate::ReviewLifecycleState::ReplacementCommitSubmitted => {
            format!(
                "aethyme broker advanced review request --session {}",
                lifecycle.session_id
            )
        }
        crate::ReviewLifecycleState::ReviewRequested => {
            format!(
                "aethyme broker advanced review show --session {}",
                lifecycle.session_id
            )
        }
        crate::ReviewLifecycleState::ChangesRequested => {
            "commit the replacement through the accepted session, then submit it".into()
        }
        crate::ReviewLifecycleState::ReviewSatisfied => {
            format!(
                "aethyme broker advanced review unlock --session {}",
                lifecycle.session_id
            )
        }
        crate::ReviewLifecycleState::ValidationUnlocked => {
            "validation is explicitly unlocked".into()
        }
    }
}
