//! Refusing an operation under an environment that would redirect it.

use super::*;

/// Refuse ambient repository/path/history selectors before graph verification
/// can snapshot anything, unless its isolating scope is already active.
/// Scoped Git commands strip every inherited `GIT_*` variable, so harmless
/// configuration, pager, and trace settings can be accepted without affecting
/// the boundary. Diagnostics deliberately contain no environment values.
pub(crate) fn graph_verification_environment_refusal() -> Option<&'static str> {
    if graph_verification_git_enabled() {
        return None;
    }
    std::env::vars_os()
        .any(|(key, _)| unsafe_graph_git_environment_key(&key))
        .then_some("graph verification refuses inherited Git routing/history overrides")
}

/// Read-only discovery can honor alternate global or system configuration.
/// Inherited routing and inline configuration can redirect the checkout.
pub(crate) fn repository_routing_environment_overridden() -> bool {
    std::env::vars_os().any(|(key, _)| {
        unsafe_graph_git_environment_key(&key)
            || matches!(
                key.to_str(),
                Some("GIT_CONFIG_COUNT" | "GIT_CONFIG_PARAMETERS")
            )
    })
}

/// In-process reads (`git_read`) leave every query to the program while
/// inherited Git environment could make the program answer for another
/// repository or another history, or while graph verification runs Git with
/// isolated configuration. Configuration variables (`GIT_CONFIG_GLOBAL`,
/// `GIT_CONFIG_COUNT`, ...) are allowed: no configuration changes what these
/// queries answer once grafts, replace refs and reduced trust fall back, and
/// the test harness sets them for every run.
pub(crate) fn in_process_git_environment_refused() -> bool {
    graph_verification_git_enabled()
        || std::env::vars_os().any(|(key, _)| {
            unsafe_graph_git_environment_key(&key)
                || matches!(
                    key.to_string_lossy().to_ascii_uppercase().as_str(),
                    "GIT_NO_REPLACE_OBJECTS"
                        | "GIT_DEFAULT_HASH"
                        | "GIT_DEFAULT_REF_FORMAT"
                        | "GIT_LITERAL_PATHSPECS"
                        | "GIT_GLOB_PATHSPECS"
                        | "GIT_NOGLOB_PATHSPECS"
                        | "GIT_ICASE_PATHSPECS"
                )
        })
}

/// Refuse commit commands when inherited Git environment can redirect
/// repository discovery, history, the index, or Git configuration. This is
/// checked before CLI broker discovery as well as immediately before commit.
pub(crate) fn session_commit_git_environment_refusal() -> Option<&'static str> {
    std::env::vars_os()
        .any(|(key, _)| unsafe_session_commit_git_environment_key(&key))
        .then_some(
            "broker commit refuses inherited Git routing or configuration overrides; unset them before retrying",
        )
}
