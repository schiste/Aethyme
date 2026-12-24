//! What a failed default-branch fetch before `start` leaves behind: a short,
//! sanitized copy of Git's error for the caller, and a fixed class for the
//! command's metric line. The metric never carries any of the text.

use crate::git::GitError;

const SUMMARY_LINES: usize = 3;
const SUMMARY_CHARS: usize = 300;

/// The counter naming why the fetch failed. A closed set of static names.
fn class_counter(error: &GitError) -> &'static str {
    let stderr = match error {
        GitError::TimedOut { .. } => return "start_base_fetch_failed_timeout",
        GitError::Git { stderr, .. } => stderr.to_ascii_lowercase(),
        _ => return "start_base_fetch_failed_other",
    };
    let says = |needles: &[&str]| needles.iter().any(|needle| stderr.contains(needle));
    if says(&["commit-graph"]) && says(&[".lock"]) {
        "start_base_fetch_failed_commit_graph_lock"
    } else if says(&["cannot lock ref"]) && says(&["but expected", "reference already exists"]) {
        "start_base_fetch_failed_ref_lock_race"
    } else if says(&[
        "could not resolve host",
        "could not read from remote repository",
        "unable to access",
        "connection refused",
        "connection timed out",
        "network is unreachable",
        "the remote end hung up",
        "early eof",
    ]) {
        "start_base_fetch_failed_network"
    } else {
        "start_base_fetch_failed_other"
    }
}

/// Git's own `fatal:` and `error:` lines (else its last lines), with secrets
/// and URL credentials removed, on one bounded line.
fn summarize(error: &GitError) -> String {
    let text = match error {
        GitError::Git { stderr, .. } => stderr.clone(),
        other => other.to_string(),
    };
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let mut chosen: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| line.starts_with("fatal:") || line.starts_with("error:"))
        .collect();
    if chosen.is_empty() {
        chosen = lines;
    }
    let skipped = chosen.len().saturating_sub(SUMMARY_LINES);
    let joined: String = chosen[skipped..]
        .join("; ")
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    crate::text_redaction::failure_message(&joined, SUMMARY_CHARS)
        .unwrap_or_else(|| "unknown error".into())
}

/// Count the failure's class on this command's metric and return the text for
/// its error output.
pub(crate) fn record_and_summarize(error: &GitError) -> String {
    crate::phase_telemetry::add(class_counter(error), std::time::Duration::ZERO);
    summarize(error)
}

#[cfg(test)]
#[path = "fetch_failure_tests.rs"]
mod tests;
