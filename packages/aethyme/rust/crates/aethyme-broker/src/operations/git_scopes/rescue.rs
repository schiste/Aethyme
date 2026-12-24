//! Rescue refs and their scopes.

use super::*;

/// The audit scope recorded for a session rescue push.
pub(in super::super) fn session_rescue_record_scope(rescue_ref: &str) -> String {
    format!("{SESSION_RESCUE_SCOPE_PREFIX}{rescue_ref}")
}

/// The one ref a session rescue push writes, when `args` (from `push` on) is
/// exactly `push <remote> <40 hex>:refs/aethyme/rescue/<session_id>` or the
/// same with a `-<12 hex>` suffix. Anything else is not a rescue push.
pub(in super::super) fn rescue_push_ref(args: &[String], session_id: i64) -> Option<String> {
    let [push, remote, refspec] = args else {
        return None;
    };
    if push != "push" || remote.starts_with('-') || remote.is_empty() || session_id < 0 {
        return None;
    }
    let (source, destination) = refspec.split_once(':')?;
    if source.len() != 40 || !source.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let tail = destination.strip_prefix(RESCUE_REF_PREFIX)?;
    let id = session_id.to_string();
    let suffix = tail.strip_prefix(id.as_str())?;
    let valid = suffix.is_empty()
        || suffix
            .strip_prefix('-')
            .is_some_and(|hex| hex.len() == 12 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
    valid.then(|| destination.to_string())
}

/// The rescue ref a journaled rescue push wrote, recomputed from its record.
pub(in super::super) fn recorded_rescue_ref(
    args: &[String],
    scope: &str,
    session_id: i64,
) -> Option<String> {
    let rescue_ref = rescue_push_ref(args, session_id)?;
    (scope == session_rescue_record_scope(&rescue_ref)).then_some(rescue_ref)
}
