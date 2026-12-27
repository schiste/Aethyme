//! The names of rescue refs and backoff records.

use super::*;

pub(super) fn backoff_key(session_id: i64) -> String {
    format!("session_rescue.backoff.{session_id}")
}

/// The ref a session's head is rescued under, or `None` when `session_id`
/// or `commit` could make an unsafe name. Only ever under [`RESCUE_REF_PREFIX`].
pub(super) fn rescue_ref_names(session_id: i64, commit: &str) -> Option<(String, String)> {
    if session_id < 0 || commit.len() < 12 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let primary = format!("{RESCUE_REF_PREFIX}{session_id}");
    let suffixed = format!("{primary}-{}", &commit[..12]);
    Some((primary, suffixed))
}
