//! Which events and paths a report may carry.

use super::*;

pub(super) fn gate_failed(outcome: &GateRunOutcome) -> bool {
    outcome.exit_code.is_some_and(|code| code != 0)
        || matches!(outcome.status, GateStatus::Fail | GateStatus::Error)
}

pub(super) fn is_safe_event_kind(kind: &str) -> bool {
    !kind.is_empty()
        && kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

pub(super) fn is_safe_repo_relative(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.bytes().any(|byte| byte.is_ascii_control())
        || looks_like_windows_absolute(path)
    {
        return false;
    }
    !Path::new(path).is_absolute()
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn looks_like_windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/'
}
