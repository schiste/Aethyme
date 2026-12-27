//! Saying why a session was closed and how to continue.

use super::*;

/// Why the payload says the session was closed, in words.
pub(super) fn close_reason_text(payload: &Value) -> String {
    let reason = close_reason_basis(payload);
    let rescue = payload.get("rescue").and_then(|rescue| {
        Some(format!(
            "; its head {} was pushed to {} on {} before the close (restore it with `{}`)",
            rescue
                .get("commit")?
                .as_str()?
                .chars()
                .take(12)
                .collect::<String>(),
            rescue.get("ref")?.as_str()?,
            rescue.get("remote")?.as_str()?,
            rescue.get("restore")?.as_str()?,
        ))
    });
    let reason = format!("{reason}{}", rescue.unwrap_or_default());
    match (
        payload.get("holder_evidence").and_then(Value::as_str),
        payload
            .get("holder_moved_on_to_session")
            .and_then(Value::as_i64),
    ) {
        (Some("moved_on"), Some(newer)) => format!(
            "{reason}; its agent process was still running but had moved on to session \
             {newer}, and nothing was using this checkout"
        ),
        (Some("lease_expired"), _) => {
            format!("{reason}; its agent process was still running but its task lease had expired")
        }
        _ => reason,
    }
}

fn close_reason_basis(payload: &Value) -> String {
    let idle_hours = payload
        .get("idle_ms")
        .and_then(Value::as_i64)
        .map(|ms| ms / 3_600_000);
    let idle = match idle_hours {
        Some(hours) if hours >= 48 => format!("{} days", hours / 24),
        Some(hours) => format!("{hours} hours"),
        None => "a long time".into(),
    };
    let pull_requests = payload
        .get("pull_requests")
        .and_then(Value::as_array)
        .map(|links| {
            links
                .iter()
                .filter_map(|link| link.get("number").and_then(Value::as_i64))
                .map(|number| format!("#{number}"))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let head = payload
        .get("head")
        .and_then(Value::as_str)
        .map(|head| head.chars().take(12).collect::<String>());
    match payload.get("close_reason").and_then(Value::as_str) {
        Some(CLOSE_REASON_MERGED_PULL_REQUEST) => format!(
            "every pull request recorded for it merged ({pull_requests}), its HEAD {} is on \
             the default branch, its checkout was clean and it was inactive for {idle}",
            head.unwrap_or_default()
        ),
        Some(CLOSE_REASON_LANDED) => format!(
            "its HEAD {} is on the default branch, its checkout was clean and it was inactive \
             for {idle}",
            head.unwrap_or_default()
        ),
        Some(CLOSE_REASON_INACTIVE_NO_PULL_REQUEST) => format!(
            "no pull request was recorded for it and it was inactive for {idle} with no live \
             agent{}",
            if payload.get("unlanded_commits").and_then(Value::as_bool) == Some(true) {
                "; its commits are not on the default branch yet, so its branch is kept and \
                 they are bundled into a recovery archive before its checkout is retired"
            } else {
                ""
            }
        ),
        Some(CLOSE_REASON_INACTIVE_NO_WORK) => format!(
            "it never committed past its diff base, its checkout was clean, its agent was \
             gone and it was inactive for {idle}"
        ),
        _ => format!("it was inactive for {idle} with no live agent"),
    }
}

/// How to go on after an automatic close, depending on whether the checkout
/// is still on disk. The checkout gets no grace period: the broker retires
/// it soon after the close (committed work stays on the session branch;
/// anything else goes into a verified recovery archive first).
pub(super) fn continuation(worktree_path: &str) -> String {
    match std::fs::symlink_metadata(worktree_path) {
        Ok(_) => format!(
            "Its checkout {worktree_path} is still on disk for now; the broker retires it shortly \
             (committed work stays on the session branch, anything uncommitted goes into a \
             recovery archive first). To continue there, run \
             `aethyme broker start --reuse --task \"<task>\" --short-name \"<name>\"` from \
             inside that checkout"
        ),
        Err(_) => format!(
            "Its checkout has been retired. Committed work is on the session branch; anything \
             uncommitted was kept in a recovery archive. To continue, run \
             `aethyme broker start --reuse {worktree_path} --task \"<task>\" --short-name \
             \"<name>\"`: it recreates the checkout from the session branch, or names the \
             archive and its restore steps when one holds leftovers"
        ),
    }
}
