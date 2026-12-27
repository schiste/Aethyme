//! The agent and context of a session command.

use super::*;

/// Entry point for the router. Returns a process exit code.
/// `--agent` when given, else `AETHYME_AGENT`. Resolved in the agent's own
/// process, because promotion can run from a different one (issue rescue: a
/// later `submit` or queue drain would otherwise credit whoever triggered it).
pub(in super::super) fn session_agent_identity(explicit: Option<&str>) -> Option<String> {
    explicit
        .map(str::to_string)
        .or_else(|| crate::attribution::agent_from_env().map(|identity| identity.render()))
}

pub(in super::super) fn session_context_value(
    explicit: Option<&String>,
    environment: &[&str],
) -> Option<String> {
    explicit
        .cloned()
        .or_else(|| environment.iter().find_map(|name| std::env::var(name).ok()))
}

pub(in super::super) fn session_context(
    parsed: &Parsed,
) -> Result<crate::SessionContext, UsageError> {
    // Optional: every caller written before short names existed must keep
    // working. An explicit value is validated; without one a new session
    // takes its name from the task, while `--reuse` passes none so the store
    // keeps the name the session already has.
    let short_name = match parsed.short_name.as_deref() {
        Some(value) => Some(
            crate::validate_session_short_name(value)
                .map_err(|message| UsageError::Message(message.into()))?,
        ),
        None if parsed.reuse => None,
        None => parsed
            .task
            .as_deref()
            .and_then(crate::derive_session_short_name),
    };
    Ok(crate::SessionContext::new(
        session_context_value(
            parsed.repo_name.as_ref(),
            &[
                "AETHYME_SESSION_REPO_NAME",
                "AETHYME_CHAU7_REPO_NAME",
                "AETHYME_REPO_NAME",
            ],
        ),
        session_context_value(
            parsed.tab_name.as_ref(),
            &["AETHYME_SESSION_TAB_NAME", "AETHYME_CHAU7_TAB_NAME"],
        ),
        session_context_value(
            parsed.ai_provider.as_ref(),
            &[
                "AETHYME_SESSION_AI_PROVIDER",
                "AETHYME_CHAU7_AI_PROVIDER",
                "AETHYME_AI_PROVIDER",
            ],
        ),
    )
    .with_short_name(short_name))
}
