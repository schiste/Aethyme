//! The warnings about edits and history writes there.

use super::*;

/// The warning for an edit in a primary checkout.
pub(crate) fn render_edit_warning(edits: &[PrimaryEdit]) -> String {
    let files = edits
        .iter()
        .take(3)
        .map(|edit| format!("`{}`", edit.relative))
        .collect::<Vec<_>>()
        .join(", ");
    let more = edits.len().saturating_sub(3);
    let files = if more > 0 {
        format!("{files} and {more} more")
    } else {
        files
    };
    format!(
        "Aethyme warning: {files} is in this repository's PRIMARY checkout ({}), not in a \
broker session worktree. Edits here are invisible to other sessions and, once committed or \
left dirty, hold the main-checkout sync and strand the work.\n\
Next: aethyme broker start --task \"<task>\" --short-name \"<short name>\" (or `--reuse` to \
continue an existing session), then make this edit under the worktree it reports. If you \
mean to work in this checkout, register that with `aethyme broker start --adopt --task \
\"<task>\" --short-name \"<short name>\"`.",
        edits[0].root.display()
    )
}

/// The stronger warning for a history write on the primary checkout's default
/// branch.
pub(crate) fn render_history_warning(writes: &[PrimaryHistoryWrite]) -> String {
    let first = &writes[0];
    let verbs = writes
        .iter()
        .map(|write| format!("git {}", write.verb))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Aethyme WARNING: `{verbs}` is about to run in this repository's PRIMARY checkout ({}) \
on its default branch `{}`. A commit made here leaves the main-checkout sync holding with \
`local_commits` indefinitely and is not on any session branch or pull request.\n\
Do this instead: aethyme broker start --task \"<task>\" --short-name \"<short name>\" (or \
`--reuse`), apply the change in the worktree it reports, and commit there. If the commit \
already exists here, cherry-pick it into a session branch, say so in your report, and leave \
restoring the primary checkout to its owner. If this checkout is meant to be a session, \
register it with `aethyme broker start --adopt --task \"<task>\" --short-name \"<short name>\"`.",
        first.root.display(),
        first.branch
    )
}
