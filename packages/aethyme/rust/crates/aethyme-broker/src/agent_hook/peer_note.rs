//! Render the note about another session.

use super::*;

fn preview(task: &str) -> String {
    let task = task.trim();
    if task.chars().count() <= 60 {
        return task.to_string();
    }
    let cut: String = task.chars().take(59).collect();
    format!("{}…", cut.trim_end())
}

/// The other session, as much of it as a note shows.
pub(super) struct PeerSession<'a> {
    pub(super) id: i64,
    pub(super) short_name: Option<&'a str>,
    pub(super) task: Option<&'a str>,
}

/// At most three lines: who and where, the conflict verdict, and the
/// command that reaches the other agent.
pub(super) fn render_peer_note(
    me: i64,
    other: &PeerSession<'_>,
    path: &str,
    change: &PeerChange,
    conflicting: Option<&[String]>,
) -> String {
    let name = other
        .short_name
        .map(|name| format!(" ({name})"))
        .unwrap_or_default();
    let task = other
        .task
        .map(|task| format!(" working on \"{}\"", preview(task)))
        .unwrap_or_default();
    let symbols = if change.symbols.is_empty() {
        String::new()
    } else {
        format!(
            " in {}",
            change
                .symbols
                .iter()
                .take(2)
                .map(|symbol| format!("`{symbol}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let verdict = match conflicting {
        Some(paths) if paths.iter().any(|conflict| conflict == path) => {
            "At the last check Git would conflict with your change to this file."
        }
        Some(_) => "At the last check your changes to this file merged cleanly.",
        None => "Not compared yet: edits to the same lines will conflict.",
    };
    format!(
        "Aethyme: session {}{name}{task} is also changing `{path}` ({}{symbols}). {verdict}\n  \
         coordinate: aethyme broker advanced note send --session {me} --to-session {} --message \"…\"",
        other.id, change.where_, other.id
    )
}
