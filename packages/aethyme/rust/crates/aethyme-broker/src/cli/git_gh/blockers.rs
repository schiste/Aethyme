//! `broker blockers` and `broker unblock`.

use super::*;

pub(in super::super) fn coordination_wait_summary(
    operation: &crate::CoordinatedOperation,
) -> Option<String> {
    if operation.status != crate::OperationStatus::Prepared {
        return None;
    }
    let details = operation
        .details_json
        .as_deref()
        .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())?;
    let wait = details.get("coordination_wait")?;
    let holder = wait.get("holder")?;
    let holder_name = match (
        holder
            .get("operation_id")
            .and_then(serde_json::Value::as_i64),
        holder.get("session_id").and_then(serde_json::Value::as_i64),
    ) {
        (Some(operation_id), Some(session_id)) => {
            format!("operation {operation_id} (session {session_id})")
        }
        (Some(operation_id), None) => format!("operation {operation_id}"),
        _ => wait
            .get("holder_description")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("an unrecorded holder")
            .to_string(),
    };
    let waiting_started_at = wait
        .get("waiting_started_at")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(operation.created_at);
    let waited_seconds = now_ms().saturating_sub(waiting_started_at).max(0) as u64 / 1_000;
    Some(format!(
        "waiting for {holder_name} for {}",
        crate::operations::humanize_duration(waited_seconds)
    ))
}

pub(in super::super) const UNBLOCK_USAGE: &str = "usage: aethyme broker unblock <id> [--outcome <succeeded|failed>] [--reason <text>] [--confirm <generation>] [--json]";

pub(in super::super) fn render_blockers(report: &crate::BlockerReport) {
    if report.blockers.is_empty() {
        out!("blockers: none");
    }
    for blocker in &report.blockers {
        out!(
            "blocker {} [{} {}{}]: {}",
            blocker.id,
            blocker.kind.as_str(),
            match blocker.scope {
                crate::BlockerScope::Repo => "repo",
                crate::BlockerScope::Host => "host",
                crate::BlockerScope::Session => "session",
            },
            if blocker.safe_to_clear_automatically {
                ", safe to clear"
            } else {
                ""
            },
            blocker.cause
        );
        if let Some(inspect) = &blocker.inspect {
            out!("  inspect: {inspect}");
        }
        out!("  clear: {}", blocker.clear);
    }
    if let Some(pair) = &report.paired_recovery {
        out!(
            "recovery order: {} are the halves of one killed write; clearing one alone is not a recovery",
            pair.blockers.join(" + ")
        );
        for (index, step) in pair.steps.iter().enumerate() {
            out!("  {}. {step}", index + 1);
        }
    }
    for source in &report.unavailable {
        out!(
            "blockers: could not read {}: {} -- the list above is incomplete",
            source.source,
            source.error
        );
    }
}

pub(in super::super) fn run_unblock(parsed: Parsed) -> Result<(), UsageError> {
    let [id] = parsed.positional.as_slice() else {
        return Err(UsageError::Message(UNBLOCK_USAGE.into()));
    };
    crate::BlockerRef::parse(id)
        .map_err(|reason| UsageError::Message(format!("{reason}\n{UNBLOCK_USAGE}")))?;
    let outcome = match parsed.outcome.as_deref() {
        None => None,
        Some("succeeded") => Some(true),
        Some("failed") => Some(false),
        Some(_) => {
            return Err(UsageError::Message(format!(
                "--outcome must be succeeded or failed\n{UNBLOCK_USAGE}"
            )));
        }
    };
    let mut broker = open_broker(false)?;
    let request = crate::UnblockRequest {
        id: id.clone(),
        outcome,
        reason: parsed.reason.clone(),
        confirm: parsed.confirm.clone(),
    };
    match broker.unblock(&request)? {
        crate::UnblockOutcome::Cleared(report) => {
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!("unblocked {}: {}", report.id, report.action);
            }
            Ok(())
        }
        crate::UnblockOutcome::Refused(refusal) => {
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&refusal)?);
                return Err(UsageError::SilentExit(crate::exit_status::REFUSED));
            }
            let flags = if refusal.required_flags.is_empty() {
                String::new()
            } else {
                format!("; required: {}", refusal.required_flags.join(" "))
            };
            Err(UsageError::Exit {
                message: format!("unblock {} refused: {}{flags}", refusal.id, refusal.reason),
                code: crate::exit_status::REFUSED,
            })
        }
    }
}

/// `broker blockers`.
pub(in super::super) fn run_blockers(parsed: Parsed) -> Result<(), UsageError> {
    if !parsed.positional.is_empty() {
        return Err(UsageError::Message(
            "blockers does not accept positional arguments; usage: aethyme broker unblock [--json]"
                .into(),
        ));
    }
    let broker = open_broker(parsed.read_only_snapshot)?;
    let report = broker.blockers();
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_blockers(&report);
    }
    Ok(())
}
