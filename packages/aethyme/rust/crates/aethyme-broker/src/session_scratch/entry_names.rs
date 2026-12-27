//! The names a scratch directory may have.

use super::*;

/// The entry name for `session_id` created at `created_ms`, with an optional
/// collision suffix.
pub(super) fn entry_name(session_id: i64, created_ms: i64, attempt: u32) -> String {
    let created = u64::try_from(created_ms.max(0)).unwrap_or(0);
    if attempt == 0 {
        format!("s{session_id}-{created:x}")
    } else {
        format!("s{session_id}-{created:x}-{attempt}")
    }
}

/// Whether `name` is an entry name the broker writes for `session_id`:
/// `s<session>-<lowercase hex>` or `s<session>-<lowercase hex>-<decimal>`.
pub(crate) fn is_entry_name_for(name: &str, session_id: i64) -> bool {
    if name.len() > ENTRY_NAME_MAX {
        return false;
    }
    let Some(rest) = name.strip_prefix(&format!("s{session_id}-")) else {
        return false;
    };
    let mut parts = rest.split('-');
    let hex = parts.next().unwrap_or_default();
    let suffix = parts.next();
    parts.next().is_none()
        && !hex.is_empty()
        && hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        && suffix
            .is_none_or(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `name` has the shape of any broker scratch entry (any session).
pub(crate) fn is_entry_name(name: &str) -> bool {
    name.strip_prefix('s')
        .and_then(|rest| rest.split_once('-'))
        .and_then(|(session, _)| session.parse::<i64>().ok())
        .is_some_and(|session| is_entry_name_for(name, session))
}

/// Whether `path` is absolute and made of normal components only (no `.`,
/// `..` or prefix), so walking it component by component means what it says.
pub(super) fn plain_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
}
