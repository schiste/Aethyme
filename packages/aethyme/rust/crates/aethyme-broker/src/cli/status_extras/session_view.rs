//! The session blocks of `status --session`.

use super::*;

/// The `session` block `status --session <id> --json` adds: everything an
/// agent polls for about its own session, from local state only. Nothing here
/// reaches the network: the pull request comes from the broker's own watch
/// records, and mergeability and required checks, which it does not record,
/// are reported unknown rather than fetched.
pub(crate) fn session_block(
    broker: &crate::Broker,
    session_id: i64,
    session_advice: &[crate::StatusAdvice],
) -> Value {
    let session = match broker.store_ref().session(session_id) {
        Ok(session) => session,
        Err(error) => {
            return json!({
                "id": session_id,
                "error": format!("session record could not be read: {error}"),
                "pr": Value::Null,
                "pr_state": "unknown",
                "next_action": Value::Null,
            });
        }
    };
    let push = broker.session_push_state(session_id);
    let (head_oid, remote_oid, unpushed_commits, push_state_error) = match &push {
        Ok(state) => (
            json!(state.head_oid),
            json!(state.remote_oid),
            json!(state.unpushed_commits),
            Value::Null,
        ),
        Err(error) => (
            Value::Null,
            Value::Null,
            Value::Null,
            json!(error.to_string()),
        ),
    };
    let watch = broker
        .store_ref()
        .session_pull_request_watch(session_id)
        .ok()
        .flatten();
    let (pr, pr_state) = match &watch {
        Some(watch) => (
            json!({
                "number": watch.pr_number,
                "repository": watch.display_repository,
                "draft": watch.is_draft,
                "head_sha": watch.head_sha,
                "head_matches_local": push
                    .as_ref()
                    .ok()
                    .map(|state| state.head_oid == watch.head_sha),
                "mergeable": Value::Null,
                "merge_state": Value::Null,
                "required_checks": Value::Null,
                "unknown_fields": ["mergeable", "merge_state", "required_checks"],
                "watch_id": watch.id,
                "watch_status": watch.status.as_str(),
                "observed_at_ms": watch.last_polled_at,
                "source": "pr_watch",
            }),
            "recorded",
        ),
        None => (Value::Null, "unknown"),
    };
    let preparation = broker.preparation_status(session_id);
    let preparation_value = match &preparation {
        Ok(status) => json!({
            "state": status.state.as_str(),
            "reason": status.reason,
            "next_action": status.next_action,
        }),
        Err(error) => json!({
            "state": "unknown",
            "error": error.to_string(),
        }),
    };
    let advice: Vec<Value> = session_advice
        .iter()
        .filter_map(|item| serde_json::to_value(item).ok())
        .collect();
    let blockers: Vec<Value> = session_advice
        .iter()
        .filter(|item| item.severity == crate::StatusAdviceSeverity::Blocked)
        .map(|item| json!({"id": item.id, "summary": item.summary}))
        .collect();
    let next_action = next_action(NextActionFacts {
        session_id,
        closed: session.status.is_closed(),
        blocker_command: session_advice
            .iter()
            .filter(|item| item.severity == crate::StatusAdviceSeverity::Blocked)
            .find_map(|item| item.commands.first().cloned()),
        preparation_command: preparation.as_ref().ok().and_then(|status| {
            matches!(
                status.state,
                crate::PreparationState::Required
                    | crate::PreparationState::Stale
                    | crate::PreparationState::InProgress
                    | crate::PreparationState::Interrupted
                    | crate::PreparationState::Failed
                    | crate::PreparationState::Invalid
            )
            .then(|| status.next_action.clone())
            .flatten()
        }),
        unpushed_commits: push.as_ref().ok().map(|state| state.unpushed_commits),
        pr_recorded: watch.is_some(),
        push_enabled: crate::session_push::session_push_enabled(broker.repo_handle()),
        inspect_worktree: format!(
            "git -C '{}' status --short",
            session.worktree_path.replace('\'', "'\\''")
        ),
        untouched_branch: push.as_ref().is_ok_and(|state| {
            state.remote_oid.is_none()
                && session.diff_base.as_deref() == Some(state.head_oid.as_str())
        }),
    });
    json!({
        "id": session.id,
        "task": session.task,
        "status": session.status.as_str(),
        "branch": session.branch,
        "worktree": session.worktree_path,
        "head_oid": head_oid,
        "remote_oid": remote_oid,
        "unpushed_commits": unpushed_commits,
        "push_state_error": push_state_error,
        "pr": pr,
        "pr_state": pr_state,
        "preparation": preparation_value,
        "blockers": blockers,
        "advice": advice,
        "next_action": next_action,
    })
}

/// Routine advice is scoped to the current task; raw evidence is on demand.
pub(crate) fn routine_session_block(
    broker: &crate::Broker,
    session_id: i64,
    coordination: &crate::agent_hook::SessionCoordination,
) -> Result<Value, crate::BrokerOpError> {
    use crate::blockers::BlockerKind;

    let advice = broker.session_status_advice(session_id, crate::clock::epoch_ms())?;
    let mut block = session_block(broker, session_id, &advice);
    for item in block["advice"].as_array_mut().into_iter().flatten() {
        if let Some(item) = item.as_object_mut() {
            item.remove("evidence");
            item.remove("commands");
        }
    }
    let Some(blockers) = block["blockers"].as_array_mut() else {
        return Ok(block);
    };
    blockers.extend(coordination.actions.iter().take(10).map(|item| json!({
        "id": item.id,
        "summary": match item.kind {
            BlockerKind::Operation => "A write from this session has an unknown outcome",
            BlockerKind::ResourceLease => "A resource associated with this session needs recovery",
            BlockerKind::Pidfile => "A gate ran from this session and left a stale pidfile",
            BlockerKind::ActionRequired => "Read this worktree's .aethyme/broker-action-required.md",
            _ => "A coordination record for this session needs inspection",
        },
    })));
    if let Some(first) = coordination.actions.first()
        && block["status"] != "cleaned"
        && block["status"] != "closed"
    {
        block["next_action"] = json!({
            "command": if first.kind == BlockerKind::ActionRequired {
                let worktree = block["worktree"].as_str().unwrap_or_default().replace('\'', "'\\''");
                format!("cat '{worktree}'/.aethyme/broker-action-required.md")
            } else {
                "aethyme broker unblock".to_string()
            },
            "reason": "inspect recovery evidence for this session",
        });
    }
    block["waiting"] = json!({
        "count": coordination.waiters.len(),
        "records": coordination.waiters.iter().take(3).map(|waiter| json!({
            "kind": waiter.kind, "resource": waiter.resource, "holder": waiter.holder,
        })).collect::<Vec<_>>(),
    });
    if !coordination.waiters.is_empty()
        && block["blockers"].as_array().is_some_and(Vec::is_empty)
        && block["status"] != "closed"
        && block["status"] != "cleaned"
    {
        let command = (coordination.waiters[0].kind == crate::waiters::WAIT_COORDINATED_WRITE_LOCK)
            .then(|| format!("aethyme broker advanced operations list --session {session_id}"));
        block["next_action"] = json!({
            "command": command,
            "instruction": "let the running command return before retrying",
            "reason": "this session has a running wait",
        });
    }
    Ok(block)
}

pub(crate) fn render_routine_session(block: &Value, show_worktree: bool) -> String {
    use std::fmt::Write as _;
    let mut text = format!(
        "Aethyme session {} ({})",
        block["id"],
        block["status"].as_str().unwrap_or("unknown")
    );
    if show_worktree && let Some(worktree) = block["worktree"].as_str() {
        write!(text, "\nWorktree: {worktree}").expect("writing to String is infallible");
    }
    if let Some(count) = block["unpushed_commits"].as_u64() {
        write!(text, "\nUnpushed commits: {count}").expect("writing to String is infallible");
    }
    if let Some(number) = block["pr"]["number"].as_u64() {
        let kind = if block["pr"]["draft"] == true {
            "draft "
        } else {
            ""
        };
        let head = if block["pr"]["head_matches_local"] == true {
            ""
        } else {
            " (recorded head differs or is unknown)"
        };
        write!(text, "\nPull request: {kind}#{number}{head}")
            .expect("writing to String is infallible");
    }
    for blocker in block["blockers"].as_array().into_iter().flatten() {
        if let Some(summary) = blocker["summary"].as_str() {
            write!(text, "\nAction required: {summary}").expect("writing to String is infallible");
        }
    }
    for waiter in block["waiting"]["records"].as_array().into_iter().flatten() {
        write!(
            text,
            "\nWaiting: {} on {}",
            waiter["kind"], waiter["resource"]
        )
        .expect("writing to String is infallible");
        if let Some(holder) = waiter["holder"].as_str().filter(|text| !text.is_empty()) {
            write!(text, " ({holder})").expect("writing to String is infallible");
        }
    }
    if let (Some(command), Some(reason)) = (
        block["next_action"]["command"]
            .as_str()
            .or_else(|| block["next_action"]["instruction"].as_str()),
        block["next_action"]["reason"].as_str(),
    ) {
        write!(text, "\nNext: {command} ({reason})").expect("writing to String is infallible");
    }
    text
}
