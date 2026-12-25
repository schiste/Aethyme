//! The task lines.

use super::*;

pub(super) fn render(session: &Session, original: Option<&str>, why: Why) -> String {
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
