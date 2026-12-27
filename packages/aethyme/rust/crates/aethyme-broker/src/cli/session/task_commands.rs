//! `broker heartbeat` and `worktrees`.

use super::*;

/// `broker heartbeat`.
/// `broker task`: show or update what a session is working on.
pub(in super::super) fn run_task(parsed: Parsed) -> Result<(), UsageError> {
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let session_id = match parsed.session {
        Some(id) => id,
        None => {
            let cwd = std::env::current_dir().map_err(|e| UsageError::Message(e.to_string()))?;
            let checkout = crate::GitRepo::discover(&cwd)?;
            broker
                .store()
                .session_for_worktree(checkout.root().to_string_lossy().as_ref())?
                .ok_or(UsageError::Message(
                    "this checkout has no broker session; pass --session <id>".into(),
                ))?
                .id
        }
    };
    let mut changed = false;
    if let Some(task) = parsed.task.as_deref() {
        let previous = broker.store().set_session_task(session_id, task)?;
        changed = previous.as_deref() != Some(task);
        let by_agent = matches!(
            crate::session_holder::caller(),
            crate::session_holder::Caller::Agent(_)
        );
        crate::task_context::record_update(
            broker.main_root(),
            session_id,
            previous.as_deref(),
            task,
            by_agent,
        );
    }
    let session = broker.store().session(session_id)?;
    let original = broker.store().original_session_task(session_id)?;
    if parsed.json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "session_id": session_id,
                "task": session.task,
                "original_task": original,
                "changed": changed,
            }))?
        );
        return Ok(());
    }
    out!(
        "Session {session_id} task: {}",
        session.task.as_deref().unwrap_or("(none)")
    );
    if let Some(original) = original.filter(|original| session.task.as_ref() != Some(original)) {
        out!("Original task: {original}");
    }
    Ok(())
}

pub(in super::super) fn run_heartbeat(
    parsed: Parsed,
    heartbeat: crate::session_holder::TaskLeaseHeartbeat,
) -> Result<(), UsageError> {
    let session_id = parsed.session.ok_or(UsageError::Message(
        "heartbeat requires --session <id>".into(),
    ))?;
    match heartbeat {
        crate::session_holder::TaskLeaseHeartbeat::Renewed
        | crate::session_holder::TaskLeaseHeartbeat::Current
        | crate::session_holder::TaskLeaseHeartbeat::Upgraded => {
            if parsed.json {
                out!(
                    "{}",
                    serde_json::json!({
                        "session_id": session_id,
                        "state": heartbeat.as_str(),
                    })
                );
            } else {
                match heartbeat {
                    crate::session_holder::TaskLeaseHeartbeat::Upgraded => {
                        out!("Enabled the guarded task lease for session {session_id}.")
                    }
                    crate::session_holder::TaskLeaseHeartbeat::Renewed => {
                        out!("Renewed the guarded task lease for session {session_id}.")
                    }
                    _ => out!("Session {session_id}'s task lease is current."),
                }
            }
            Ok(())
        }
        crate::session_holder::TaskLeaseHeartbeat::NotHolder => Err(UsageError::Message(format!(
            "this process is not the recorded holder of session {session_id}"
        ))),
        crate::session_holder::TaskLeaseHeartbeat::LegacyProtected => {
            Err(UsageError::Message(format!(
                "session {session_id} has a legacy or unsupported holder binding; it remains protected from task-lease expiry"
            )))
        }
    }
}

/// `broker worktrees`.
pub(in super::super) fn run_worktrees(parsed: Parsed) -> Result<(), UsageError> {
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let sizing = if parsed.measure {
        crate::WorktreeSizing::Measure
    } else {
        crate::WorktreeSizing::Bounded {
            budget: crate::WORKTREE_REPORT_SIZE_BUDGET,
        }
    };
    let report = broker.worktree_report(sizing)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_worktree_report(&report);
    }
    Ok(())
}
