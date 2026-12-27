//! Recording that a session was closed before its time limit.

use super::*;

/// The checks of the early-close rule a close before the class window
/// passed, in the order they ran, as recorded on its `session.abandoned`
/// event (`early_close`).
pub(crate) const EARLY_CLOSE_CHECKS: [&str; 7] = [
    "no_operation_in_progress",
    "no_stash_on_branch",
    "head_and_branch_contained",
    "no_staged_change",
    "no_unstaged_change",
    "no_hidden_index_entries",
    "no_untracked_file",
];

/// Mark a close payload as an early close: before the work-class window,
/// because nothing on the session could be lost.
pub(crate) fn with_early_close(payload: &str) -> String {
    let mut value: Value =
        serde_json::from_str(payload).unwrap_or_else(|_| Value::Object(Default::default()));
    if let Value::Object(fields) = &mut value {
        fields.insert(
            "early_close".into(),
            json!({
                "rule": "nothing_on_the_session_can_be_lost",
                "checks": EARLY_CLOSE_CHECKS,
            }),
        );
    }
    value.to_string()
}
