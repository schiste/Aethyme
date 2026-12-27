//! `broker sync`.

use super::*;

/// The one-line next action `push` and `sync` print.
pub(super) fn prepare_next_line(command: &str) -> String {
    format!(
        "Next: dependencies were removed (idle strip or restore); prepare before building or testing: {command}"
    )
}

/// `outcome` with what freshening did, under `freshened`. Flattened rather
/// than inserted into a JSON value, which would sort the outcome's keys: the
/// legacy fields keep their order and `freshened` follows them.
#[derive(serde::Serialize)]
pub(super) struct WithFreshened<'a, T: serde::Serialize> {
    #[serde(flatten)]
    pub(super) outcome: &'a T,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) freshened: &'a Option<crate::FreshenReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) file_rules: &'a Option<crate::FileRuleReport>,
}

/// `report` with `preparation_next_action` when there is one.
pub(super) fn with_prepare_next(
    mut report: serde_json::Value,
    next: Option<&str>,
) -> serde_json::Value {
    if let (Some(next), Some(object)) = (next, report.as_object_mut()) {
        object.insert("preparation_next_action".into(), next.into());
    }
    report
}

pub(in super::super) fn run_sync(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.all {
        if parsed.session.is_some() {
            return Err(UsageError::Message(
                "sync --all cannot be combined with --session".into(),
            ));
        }
        let mut broker = open_broker(parsed.read_only_snapshot)?;
        let sessions = broker
            .store()
            .live_sessions()?
            .into_iter()
            .map(|session| session.id)
            .collect::<Vec<_>>();
        let mut reports = Vec::new();
        let mut failures = Vec::new();
        for session_id in sessions {
            // Skip a session another invocation is catching up right now.
            let _lock = if parsed.read_only_snapshot {
                None
            } else {
                match broker
                    .session_freshen_lock_within(session_id, std::time::Duration::from_millis(500))
                {
                    Some(lock) => Some(lock),
                    None => {
                        failures.push(serde_json::json!({
                            "session_id": session_id,
                            "error": "skipped: another push, submit or sync is catching \
                                      this session up",
                        }));
                        continue;
                    }
                }
            };
            match broker.sync_session_with(session_id, parsed.unstack) {
                Ok(report) => reports.push(report),
                Err(error) => failures.push(serde_json::json!({
                    "session_id": session_id,
                    "error": error.to_string(),
                })),
            }
        }
        if parsed.json {
            out!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "sessions_scanned": reports.len() + failures.len(),
                    "reports": reports,
                    "failures": failures,
                }))?
            );
        } else {
            for report in &reports {
                out!(
                    "session {}: {:?} ({})",
                    report.session_id,
                    report.outcome,
                    report.branch
                );
                for path in &report.conflicts {
                    out!("  conflict: {path}");
                }
            }
            for failure in &failures {
                out!(
                    "session {}: sync failed: {}",
                    failure["session_id"].as_i64().unwrap_or_default(),
                    failure["error"].as_str().unwrap_or("unknown error")
                );
            }
        }
        if !failures.is_empty() {
            return Err(UsageError::SilentExit(crate::exit_status::REFUSED));
        }
        return Ok(());
    }
    let session = parsed.session.ok_or(UsageError::Message(
        "sync requires --session <id> or --all".into(),
    ))?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    // Do not move a branch another push or submit is catching up.
    let freshen_lock = if parsed.read_only_snapshot {
        None
    } else {
        broker.session_freshen_lock(session)
    };
    if !parsed.read_only_snapshot && freshen_lock.is_none() {
        return Err(UsageError::Exit {
            message: format!(
                "session {session} is being caught up by another push, submit or sync; \
                 nothing was changed. Retry when it finishes"
            ),
            code: crate::exit_status::REFUSED,
        });
    }
    let report = broker.sync_session_with(session, parsed.unstack)?;
    let conflict = report.outcome == crate::SyncOutcome::Conflict;
    let prepare_next = stripped_next_action(&broker, session);
    if parsed.json {
        out!(
            "{}",
            serde_json::to_string_pretty(&with_prepare_next(
                serde_json::to_value(&report)?,
                prepare_next.as_deref()
            ))?
        );
    } else {
        if let Some(note) = &report.stack_note {
            out!("Stack: {note}");
        }
        let short = |oid: &str| oid[..oid.len().min(12)].to_string();
        match report.outcome {
            crate::SyncOutcome::AlreadyCurrent => out!(
                "Session {} is current: {} contains {} at {}",
                report.session_id,
                report.branch,
                report.default_ref,
                short(&report.default_commit)
            ),
            crate::SyncOutcome::Synced => {
                // Name the direction and say nothing left this machine: "merged
                // into published branch" read as "my branch is published"
                // (2026-10-03), when only the local session branch moved.
                let (action, remote_state) = match report.strategy {
                    crate::SyncStrategy::Rebase => (
                        format!("rebased {} onto {}", report.branch, report.default_ref),
                        "the branch is not on the remote yet",
                    ),
                    // `None` never accompanies `Synced`.
                    crate::SyncStrategy::Merge | crate::SyncStrategy::None => (
                        format!("merged {} into {}", report.default_ref, report.branch),
                        "the remote branch is unchanged",
                    ),
                };
                out!(
                    "Synced session {} locally: {action}, bringing in {} commit(s): {} -> {}",
                    report.session_id,
                    report.behind_before,
                    short(&report.before),
                    short(&report.after)
                );
                out!("  Nothing was pushed: {remote_state}.");
                if let Some(next) = &report.next_action {
                    out!("  Next: `{next}` to publish it.");
                }
            }
            crate::SyncOutcome::Conflict => {
                eprintln!(
                    "✗ not synced: catching up with {} ({} commit(s) behind) would conflict; \
                     nothing was changed",
                    report.default_ref, report.behind_before
                );
                for path in &report.conflicts {
                    eprintln!("  conflict: {path}");
                }
                eprintln!("  resolve by hand:");
                for command in &report.manual_commands {
                    eprintln!("    {command}");
                }
            }
        }
        if let Some(note) = &report.fetch_note {
            out!("  note: {note}");
        }
        if let Some(next) = &prepare_next {
            out!("{}", prepare_next_line(next));
        }
    }
    if conflict {
        return Err(UsageError::SilentExit(crate::exit_status::REFUSED));
    }
    Ok(())
}
