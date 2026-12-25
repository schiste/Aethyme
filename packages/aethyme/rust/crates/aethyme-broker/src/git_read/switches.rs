//! What turns in-process reads off.

use super::*;

pub(super) fn disabled_by_environment(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "on" | "yes"
        )
    })
}

/// An ancestry walk cannot be interrupted, so it runs in-process only when
/// no caller bounds Git: under an active deadline or a shortened
/// `AETHYME_GIT_TIMEOUT_SECS`, Git keeps enforcing the bound callers expect.
pub(super) fn ancestry_walk_unbounded_ok() -> bool {
    crate::git::active_git_deadline().is_none()
        && crate::git::git_timeout() >= crate::git::default_git_timeout()
}
