//! `broker adopt`, `prepare` and `handoff`.

use super::*;

/// `broker adopt`.
pub(in super::super) fn run_adopt(parsed: Parsed) -> Result<(), UsageError> {
    run_adopt_with(parsed, None)
}

/// `broker prepare`.
/// How long `prepare` waits for a shared preparation cache another session
/// holds when `--wait` is not given.
///
/// Shared caches are serialized host-wide, so two sessions preparing at once
/// is ordinary contention, not an error. Refusing immediately made the caller
/// poll by hand: measured on 2026-11-11, 29% of `prepare` runs in the busiest
/// repository exited with "exclusive key is held" and were simply retried.
/// `--wait 0s` keeps the fail-fast behaviour.
pub(in super::super) const DEFAULT_PREPARE_SHARED_CACHE_WAIT: std::time::Duration =
    std::time::Duration::from_secs(600);

pub(in super::super) fn run_prepare(parsed: Parsed) -> Result<(), UsageError> {
    let session_id = parsed
        .session
        .ok_or_else(|| UsageError::Message("prepare requires --session <id>".into()))?;
    match parsed.positional.first().map(String::as_str) {
        Some("status") => {
            if parsed.positional.len() != 1 {
                return Err(UsageError::Message(
                    "prepare status accepts no additional arguments".into(),
                ));
            }
            if parsed.offline || parsed.wait.is_some() {
                return Err(UsageError::Message(
                    "--offline and --wait apply only to preparation execution".into(),
                ));
            }
            let broker = open_broker(true)?;
            let status = broker.preparation_status(session_id)?;
            render_preparation_status(&status, parsed.json)?;
        }
        None => {
            let wait = parsed
                .wait
                .as_deref()
                .map(parse_resource_duration)
                .transpose()?
                .unwrap_or(DEFAULT_PREPARE_SHARED_CACHE_WAIT);
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            if parsed.json {
                broker.keep_stdout_for_preparation_report();
            }
            let report = broker.prepare_session(session_id, parsed.offline, wait)?;
            telemetry::set_command_metric_details(report.metric_details());
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Preparation {:?} for session {} (digest {})",
                    report.state,
                    report.session_id,
                    short_sha(&report.digest)
                );
                for step in &report.steps {
                    out!(
                        "  {}: {} (exit {:?})",
                        step.name,
                        if step.succeeded { "passed" } else { "failed" },
                        step.exit_code
                    );
                }
                if report.shared_cache_coordinated {
                    out!("Shared cache: coordinated host-wide");
                }
                out!("Next: {}", report.next_action);
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown prepare action {other:?}; expected status or no action"
            )));
        }
    }
    Ok(())
}

/// `broker handoff`.
pub(in super::super) fn run_handoff(parsed: Parsed) -> Result<(), UsageError> {
    // Refuse a malformed selector before the writable open below, whose
    // startup maintenance a refused command must not trigger.
    match (parsed.session, parsed.worktree.as_deref()) {
        (Some(_), Some(_)) => {
            return Err(UsageError::Message(
                "handoff takes either --session <id> or --worktree <path>, not both".into(),
            ));
        }
        (None, None) => {
            return Err(UsageError::Message(
                "handoff requires --session <id> or --worktree <path>".into(),
            ));
        }
        _ => {}
    }
    let broker = open_broker(parsed.read_only_snapshot)?;
    let report = match (parsed.session, parsed.worktree.as_deref()) {
        (Some(session), None) => broker.latest_handoff_for_session(session)?,
        (None, Some(worktree)) => {
            let worktree = resolve_handoff_worktree(worktree)?;
            broker.latest_handoff_for_worktree(&worktree)?
        }
        (Some(_), Some(_)) => {
            return Err(UsageError::Message(
                "handoff takes either --session <id> or --worktree <path>, not both".into(),
            ));
        }
        (None, None) => {
            return Err(UsageError::Message(
                "handoff requires --session <id> or --worktree <path>".into(),
            ));
        }
    };
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_handoff_report(&report);
    }
    Ok(())
}
