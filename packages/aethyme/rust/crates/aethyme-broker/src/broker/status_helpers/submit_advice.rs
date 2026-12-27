//! Advice on the latest submission of a session.

use super::*;

/// Whether a `Submitted` entry was deferred because the host could not judge
/// it, rather than still being in flight. Both share the status; only the
/// marker the submission records tells them apart.
pub(crate) fn submission_was_deferred(entry: &MergeQueueEntry) -> bool {
    entry.status == MergeStatus::Submitted
        && entry
            .details_json
            .as_deref()
            .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
            .and_then(|details| details.get("deferred").and_then(serde_json::Value::as_bool))
            .unwrap_or(false)
}

pub(in super::super) fn deferred_submit_advice(
    agent: &AgentView,
    entry: &MergeQueueEntry,
) -> StatusAdvice {
    let failures = gate_failures(entry.details_json.as_deref());
    let gate_names: Vec<String> = failures
        .iter()
        .map(|failure| failure.name.clone())
        .collect();
    let summary = format!(
        "session {} latest submit qid {} was deferred: {} did not complete on this host \
         (resource, disk, or first timeout); the change was not judged. Inspect the gate \
         evidence before retrying. Use only authorized validation; remote checks on the exact \
         revision may help if repository policy permits, but do not complete this submission",
        agent.session.id,
        entry.id,
        if gate_names.is_empty() {
            "a selected gate".to_string()
        } else {
            gate_names.join(", ")
        }
    );
    let mut evidence = queue_evidence(entry);
    evidence.extend(failures.iter().map(GateFailure::evidence));
    StatusAdvice {
        id: "session.latest-submit-deferred",
        severity: StatusAdviceSeverity::Blocked,
        reason: "submit_deferred",
        summary,
        session_id: Some(agent.session.id),
        queue_entry_id: Some(entry.id),
        evidence,
        commands: vec![
            "aethyme broker advanced resources list".into(),
            "aethyme broker gc plan".into(),
            format!("aethyme broker submit --session {}", agent.session.id),
        ],
    }
}

pub(in super::super) fn rejected_submit_advice(
    agent: &AgentView,
    entry: &MergeQueueEntry,
) -> StatusAdvice {
    let failures = gate_failures(entry.details_json.as_deref());
    let gate_names: Vec<String> = failures
        .iter()
        .map(|failure| failure.name.clone())
        .collect();
    let environmental = crate::exit_status::failures_are_environmental(
        failures
            .iter()
            .map(|failure| failure.failure_class.as_deref()),
    );
    let summary = if environmental {
        format!(
            "session {} latest submit qid {} was rejected: {} reported an environment or resource \
             error; inspect the gate log to distinguish host problems from test output before \
             deciding whether to fix code or retry",
            agent.session.id,
            entry.id,
            gate_names.join(", ")
        )
    } else if gate_names.is_empty() {
        format!(
            "session {} latest submit qid {} was rejected; inspect the gate details, commit a fix, then resubmit",
            agent.session.id, entry.id
        )
    } else {
        format!(
            "session {} latest submit qid {} was rejected by {}; commit a fix, then resubmit",
            agent.session.id,
            entry.id,
            gate_names.join(", ")
        )
    };

    let mut evidence = queue_evidence(entry);
    if failures.is_empty() {
        evidence.push("gate details unavailable or did not include a failing gate".into());
    } else {
        evidence.extend(failures.iter().map(GateFailure::evidence));
    }

    let worktree = shell_quote(&agent.session.worktree_path);
    StatusAdvice {
        id: "session.latest-submit-rejected",
        severity: StatusAdviceSeverity::Blocked,
        reason: "submit_rejected",
        summary,
        session_id: Some(agent.session.id),
        queue_entry_id: Some(entry.id),
        evidence,
        commands: vec![
            format!("git -C {worktree} status --short"),
            format!(
                "aethyme broker advanced gates run --session {}",
                agent.session.id
            ),
            format!("aethyme broker submit --session {}", agent.session.id),
        ],
    }
}

pub(in super::super) fn conflict_submit_advice(
    agent: &AgentView,
    entry: &MergeQueueEntry,
) -> StatusAdvice {
    let conflicts = details_string_array(entry.details_json.as_deref(), "conflicts");
    let blockers = details_i64_array(entry.details_json.as_deref(), "blocking_sessions");
    let conflict_count = conflicts.len();
    let summary = if conflict_count == 0 {
        format!(
            "session {} latest submit qid {} conflicted; read the action-required file, rebase, then resubmit",
            agent.session.id, entry.id
        )
    } else {
        format!(
            "session {} latest submit qid {} conflicted on {} path(s); rebase, resolve, then resubmit",
            agent.session.id, entry.id, conflict_count
        )
    };

    let mut evidence = queue_evidence(entry);
    evidence.extend(path_evidence("conflict", &conflicts));
    if !blockers.is_empty() {
        let labels: Vec<String> = blockers.iter().map(i64::to_string).collect();
        evidence.push(format!("blocking sessions {}", labels.join(", ")));
    }

    let worktree = shell_quote(&agent.session.worktree_path);
    StatusAdvice {
        id: "session.latest-submit-conflict",
        severity: StatusAdviceSeverity::Blocked,
        reason: "submit_conflict",
        summary,
        session_id: Some(agent.session.id),
        queue_entry_id: Some(entry.id),
        evidence,
        commands: vec![
            format!(
                "aethyme broker advanced repair --session {}",
                agent.session.id
            ),
            format!("aethyme broker submit --session {}", agent.session.id),
            format!("cat {}/{}", worktree, crate::ACTION_REQUIRED_RELPATH),
        ],
    }
}
