//! `broker finish` and `close`.

use super::*;

/// What `broker finish` gives its closing Git checks when `--timeout` is
/// absent. The checks are read-only until the close, so the limit only bounds
/// a hung Git; it was 10 s until 2026-11-11, when 640 of 4,490 recorded
/// finishes (14%) had expired at it and been retried by hand with the doubled
/// value the refusal prints. Successful finishes ran 12 s at the median and
/// 44 s at the 90th percentile end to end.
const FINISH_GIT_DEADLINE_SECONDS: u64 = 60;

/// `broker finish`.
pub(in super::super) fn run_finish(parsed: Parsed) -> Result<(), UsageError> {
    let session = parsed
        .session
        .ok_or(UsageError::Message("finish requires --session <id>".into()))?;
    let abandon_reason = abandon_reason(&parsed)?;
    let timeout_seconds = parsed
        .timeout_seconds
        .unwrap_or(FINISH_GIT_DEADLINE_SECONDS);
    if !(1..=86_400).contains(&timeout_seconds) {
        return Err(UsageError::Message(
            "finish --timeout must be between 1 and 86400 seconds".into(),
        ));
    }
    // Open outside the deadline: opening runs host-wide maintenance (the
    // autonomous artifact sweep) whose cost depends on every repository on the
    // machine, not on this session, and would otherwise spend the budget
    // before the first finish check runs.
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    telemetry::set_metric_repository(broker.main_root());
    let options = crate::FinishOptions {
        keep_worktree: parsed.keep_worktree,
    };
    let report = match crate::git::with_git_deadline(
        std::time::Duration::from_secs(timeout_seconds),
        || -> Result<_, UsageError> {
            Ok(match abandon_reason {
                Some(reason) => broker.finish_abandoning_unpushed(session, options, reason)?,
                None => broker.finish_with_options(session, options)?,
            })
        },
    ) {
        Ok(report) => report,
        Err(error) => {
            // Read the record back rather than infer it: the deadline can
            // fall before the close or, for an artifact read, after it.
            let state = broker
                .store()
                .session(session)
                .ok()
                .map(|record| record.status);
            return Err(finish_error_context(error, timeout_seconds, session, state));
        }
    };
    if report.status == crate::FinishStatus::Blocked {
        let message = "session is not ready to finish";
        if parsed.json {
            let mut value = serde_json::to_value(&report)?;
            value
                .as_object_mut()
                .expect("finish report is an object")
                .insert(
                    "error".into(),
                    serde_json::json!({
                        "code": crate::exit_status::REFUSED,
                        "message": message,
                    }),
                );
            out!("{}", serde_json::to_string_pretty(&value)?);
            return Err(UsageError::SilentExit(crate::exit_status::REFUSED));
        }
        render_finish_report(&report);
        return Err(UsageError::Exit {
            message: message.into(),
            code: crate::exit_status::REFUSED,
        });
    }
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_finish_report(&report);
    }
    // After the report: the session is closed either way, and a repack that
    // cannot be started must not turn a finished session into a failure.
    if let Ok(Some(estimate)) = broker.maybe_start_object_store_maintenance() {
        eprintln!(
            "note: started a background `git gc --no-prune` for about {estimate} loose Git objects"
        );
    }
    Ok(())
}

pub(super) fn finish_error_context(
    error: UsageError,
    timeout_seconds: u64,
    session: i64,
    state: Option<crate::SessionStatus>,
) -> UsageError {
    let (message, exit_code) = match error {
        UsageError::Message(message) => (message, None),
        UsageError::Exit { message, code } => (message, Some(code)),
        other => return other,
    };
    let timed_out = message.contains("did not finish within")
        || (message.contains("git ")
            && (message.contains(" timed out after ")
                || message.contains(" was not started: the command's deadline")));
    if !timed_out {
        let next = match state {
            Some(state) if !state.is_closed() => format!(
                "session {session} is still {} and nothing was closed; inspect \
                 `aethyme broker status --json`, address the original error, then retry finish",
                state.as_str()
            ),
            Some(state) => format!(
                "session {session} is already {}; do not retry finish: inspect \
                 `aethyme broker advanced handoff --session {session}` and \
                 `aethyme broker status --json`",
                state.as_str()
            ),
            None => format!(
                "the session record could not be read back; inspect \
                 `aethyme broker status --full --json` before retrying, and \
                 `aethyme broker advanced handoff --session {session}` if the session is already closed"
            ),
        };
        let message = format!("{message}; {next}");
        return match exit_code {
            Some(code) => UsageError::Exit { message, code },
            None => UsageError::Message(message),
        };
    }
    // Name what was waited on (the Git command and its limit), what state the
    // session was left in, and the one next step that state allows (#494).
    let next = match state {
        Some(state) if !state.is_closed() => format!(
            "session {session} is still {} and nothing was closed, so retrying is safe: \
             `aethyme broker finish --session {session} --timeout {}`; if it times out again, \
             check `aethyme broker status --json` for a process holding the repository",
            state.as_str(),
            timeout_seconds.saturating_mul(2).min(86_400)
        ),
        Some(state) => format!(
            "session {session} is already {}; only its follow-up work timed out, so do not \
             retry finish: inspect `aethyme broker advanced handoff --session {session}` and \
             `aethyme broker status --json`",
            state.as_str()
        ),
        None => format!(
            "the session record could not be read back; inspect \
             `aethyme broker status --full --json` \
             before retrying, and `aethyme broker advanced handoff --session {session}` if the \
             session is already closed"
        ),
    };
    let message =
        format!("finish timed out after {timeout_seconds}s waiting on Git ({message}); {next}");
    match exit_code {
        Some(code) => UsageError::Exit { message, code },
        None => UsageError::Message(message),
    }
}

/// `--abandon --reason` as one decision: abandoning unpushed work without
/// saying why would leave the record as empty as the silent close it replaces,
/// and a reason without `--abandon` authorizes nothing.
fn abandon_reason(parsed: &Parsed) -> Result<Option<&str>, UsageError> {
    let reason = parsed
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty());
    match (parsed.abandon, reason) {
        (true, Some(reason)) => Ok(Some(reason)),
        (true, None) => Err(UsageError::Message(
            "--abandon requires --reason \"<why>\"; the reason is recorded with the abandoned commits"
                .into(),
        )),
        (false, Some(_)) => Err(UsageError::Message(
            "--reason is only meaningful with --abandon".into(),
        )),
        (false, None) => Ok(None),
    }
}

/// `broker close`.
pub(in super::super) fn run_close(parsed: Parsed) -> Result<(), UsageError> {
    let session = parsed
        .session
        .ok_or(UsageError::Message("close requires --session <id>".into()))?;
    let abandon_reason = abandon_reason(&parsed)?;
    if parsed.duplicate_of.is_some() && abandon_reason.is_some() {
        return Err(UsageError::Message(
            "--duplicate-of cannot be combined with --abandon".into(),
        ));
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match (abandon_reason, parsed.duplicate_of) {
        (Some(reason), _) => broker.close_abandoning_unpushed(session, reason)?,
        (_, Some(other)) => broker.close_duplicate_session(session, other)?,
        _ => broker.close(session)?,
    }
    if parsed.json {
        out!("{}", serde_json::json!({ "closed": session }));
    } else {
        out!(
            "Session {session} closed; checkout and branch remain available. Policy may reclaim known ignored build artifacts. \
             Next task on the same worktree: `aethyme broker start --adopt --task \"...\" --short-name \"<short name>\"`."
        );
    }
    Ok(())
}
