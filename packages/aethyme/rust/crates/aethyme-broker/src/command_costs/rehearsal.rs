//! Rehearsing a rule before it exists: which commands would be sent to the
//! shared queue because they were heavy before. Nothing is refused, and the
//! agent hears nothing; [`super::rehearsal_report`] compares with what the
//! commands then used.

use super::heavy::{HeavyCommand, known};
use super::{label, log, place};
use crate::primary_checkout::shell_reading::segments;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Words that only introduce the command that really runs.
const PREFIXES: &[&str] = &[
    "env", "nice", "time", "timeout", "gtimeout", "command", "exec", "nohup", "do", "then", "else",
    "if", "while", "!", "{",
];

/// A command that the rule would have sent to the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Rehearsed {
    pub(super) at_ms: i64,
    pub(super) repository: Option<String>,
    pub(super) command: String,
    /// It was heavy in at least half of its recent runs, not just once.
    pub(super) usually: bool,
}

/// Note whether the shell command about to run would be sent to the queue.
pub(crate) fn rehearse(event: &serde_json::Value, text: &str) {
    let Some(directory) = crate::host_state::default_host_state_dir() else {
        return;
    };
    // Empty on most computers, and then the command is not even read.
    let known = known(&directory);
    if known.is_empty() {
        return;
    }
    let _span = crate::phase_telemetry::span("hook_queue_rehearsal");
    let repository = event
        .get("cwd")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .and_then(|path| place::repository(&path))
        .map(|path| path.to_string_lossy().into_owned());
    if let Some(found) = flagged(text, repository, &known, crate::clock::epoch_ms()) {
        crate::warn_unrecorded(
            "record a command for the queue rehearsal",
            log::append(&directory, log::REHEARSAL, &found),
        );
    }
}

/// The heaviest known step of `text`, unless it goes through the queue.
pub(super) fn flagged(
    text: &str,
    repository: Option<String>,
    known: &[HeavyCommand],
    at_ms: i64,
) -> Option<Rehearsed> {
    if text.contains(" resources run ") {
        return None;
    }
    let steps = steps(text);
    let row = known
        .iter()
        .filter(|row| row.repository == repository && steps.contains(&row.command))
        .max_by_key(|row| row.recent_mib.iter().max().copied())?;
    Some(Rehearsed {
        at_ms,
        repository,
        command: row.command.clone(),
        usually: row.usually(),
    })
}

/// The names of the programs `text` starts, as the watcher would name them.
pub(super) fn steps(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for segment in segments(text, None) {
        let words: Vec<&str> = segment
            .words
            .iter()
            .map(|word| word.as_deref().unwrap_or(""))
            .skip_while(|word| {
                word.is_empty()
                    || word.starts_with('-')
                    || word.contains('=')
                    || PREFIXES.contains(word)
                    // `nice -n 15`, `timeout 10m`
                    || word.starts_with(|c: char| c.is_ascii_digit())
            })
            .collect();
        match words.as_slice() {
            [shell, flag, inner, ..]
                if ["sh", "bash", "zsh"].contains(shell)
                    && flag.starts_with('-')
                    && flag.ends_with('c') =>
            {
                found.extend(steps(inner));
            }
            words => found.extend(label::label(&words.join(" "))),
        }
    }
    found
}
