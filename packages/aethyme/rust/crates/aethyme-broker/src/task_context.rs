//! A session's task, put back in front of the agent working on it.
//!
//! The task is what peers, duplicate-work checks and the promotion commit
//! read, and the first thing an agent loses when its context is compacted.
//! It is repeated on events, never on a timer, because a line that comes back
//! every few minutes is a line agents learn to skip:
//!
//! - a context that begins again (start, resume, clear, compaction);
//! - the first user prompt after the branch moved: one piece of work is
//!   committed and a new instruction arrives, which is when the goal changes;
//! - the task was changed by someone other than the agent.
//!
//! What was delivered is remembered per session beside the other hook state,
//! so losing that file only repeats a line.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{BrokerStore, Session};

const STATE_STEM: &str = "hook-task";
/// Longest task text repeated to an agent, in characters.
const MAX_TASK_CHARS: usize = 600;

/// The hook boundary asking whether the task should be repeated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Moment {
    /// The agent's context begins: start, resume, clear or compaction.
    ContextStart,
    /// The user sent a prompt.
    Prompt,
    /// A tool call finished.
    Tool,
}

/// Why the task is repeated now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    ContextStart,
    Changed,
    BranchMoved,
}

/// What this session's agent was last told.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Delivered {
    task: Option<String>,
    head: Option<String>,
}

/// The task lines to inject at `moment`, or `None` when the agent has nothing
/// new to learn. Delivery is recorded once the hook's envelope is written.
pub(crate) fn reminder(
    main_root: &Path,
    store: &BrokerStore,
    session: &Session,
    moment: Moment,
) -> Option<String> {
    let _span = crate::phase_telemetry::span("hook_task_context");
    let path = crate::agent_hook::hook_state_path(main_root, STATE_STEM, session.id)?;
    let delivered = load(&path);
    // A tool boundary never needs the branch head, and it is the hot path.
    let head = (moment != Moment::Tool)
        .then(|| {
            crate::GitRepo::discover(Path::new(&session.worktree_path))
                .and_then(|repo| repo.head_commit())
                .ok()
        })
        .flatten();
    let why = due(&delivered, session, head.as_deref(), moment)?;
    crate::phase_telemetry::add(
        match why {
            Why::ContextStart => "hook_task_on_context_start",
            Why::Changed => "hook_task_on_change",
            Why::BranchMoved => "hook_task_on_branch_moved",
        },
        std::time::Duration::ZERO,
    );
    let original = store.original_session_task(session.id).ok().flatten();
    let text = render(session, original.as_deref(), why);
    crate::agent_hook::save_after_delivery(
        path,
        serde_json::json!(Delivered {
            task: Some(session.task.clone().unwrap_or_default()),
            head: head.or(delivered.head),
        }),
    );
    Some(text)
}

/// Keep the delivery record in step with a task update. The agent that made
/// the change already knows it; anyone else's change is left to be delivered.
pub(crate) fn record_update(
    main_root: &Path,
    session_id: i64,
    previous: Option<&str>,
    task: &str,
    by_agent: bool,
) {
    let path = crate::agent_hook::hook_state_path(main_root, STATE_STEM, session_id);
    let mut delivered = path.as_deref().map(load).unwrap_or_default();
    if by_agent {
        delivered.task = Some(task.to_owned());
    } else if delivered.task.is_none() {
        delivered.task = Some(previous.unwrap_or_default().to_owned());
    }
    crate::agent_hook::save_hook_state(path.as_deref(), &delivered);
}

fn load(path: &Path) -> Delivered {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn due(
    delivered: &Delivered,
    session: &Session,
    head: Option<&str>,
    moment: Moment,
) -> Option<Why> {
    if moment == Moment::ContextStart {
        return Some(Why::ContextStart);
    }
    if delivered
        .task
        .as_deref()
        .is_some_and(|told| told != session.task.as_deref().unwrap_or_default())
    {
        return Some(Why::Changed);
    }
    // Before any delivery, the session's own base says whether work landed.
    let last = delivered.head.as_deref().or(session.diff_base.as_deref());
    (moment == Moment::Prompt && head.is_some() && last.is_some() && head != last)
        .then_some(Why::BranchMoved)
}

fn render(session: &Session, original: Option<&str>, why: Why) -> String {
    let id = session.id;
    let update = format!("aethyme broker task --session {id} --set \"<task>\"");
    let Some(task) = session
        .task
        .as_deref()
        .map(one_line)
        .filter(|task| !task.is_empty())
    else {
        return format!("Session {id} has no task. Record what it is for: {update}");
    };
    let verb = if why == Why::Changed {
        "task is now"
    } else {
        "task"
    };
    let hint = match why {
        Why::ContextStart => format!(" (if the user changes the goal: {update})"),
        Why::BranchMoved => format!(" (if this prompt changes the goal: {update})"),
        Why::Changed => String::new(),
    };
    let original = original
        .map(one_line)
        .filter(|original| *original != task)
        .map(|original| format!("\nOriginal task: {original}"))
        .unwrap_or_default();
    format!("Session {id} {verb}: {task}{hint}{original}")
}

/// Task text as one bounded line, so it cannot pass for other hook output.
fn one_line(task: &str) -> String {
    let line = task.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_TASK_CHARS {
        return line;
    }
    let cut: String = line.chars().take(MAX_TASK_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}
