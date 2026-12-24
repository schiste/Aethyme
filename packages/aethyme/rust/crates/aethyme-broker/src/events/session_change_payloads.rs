//! Payloads for session installs, context changes and unpushed abandonment.

use super::*;

/// `session.install_recorded`: the router build that started or adopted the
/// session, and the engine banner on PATH beside it (#293).
pub fn session_install_recorded_payload(
    router: &crate::version::BinaryBuild,
    engine_banner: Option<&str>,
) -> String {
    json!({
        "version": router.version,
        "revision": router.revision,
        "describe": router.describe,
        "commit": router.commit,
        "path": router.path,
        "engine_banner": engine_banner,
    })
    .to_string()
}

pub fn session_context_updated_payload(context: &crate::SessionContext) -> String {
    json!({
        "repository_name": context.repository_name,
        "tab_name": context.tab_name,
        "ai_provider": context.ai_provider,
        "short_name": context.short_name,
    })
    .to_string()
}

pub fn session_abandoned_unpushed_payload(
    session_id: i64,
    branch: &str,
    head: &str,
    unpushed_commits: u32,
    reason: &str,
) -> String {
    json!({
        "session_id": session_id,
        "branch": branch,
        "head": head,
        "unpushed_commits": unpushed_commits,
        "reason": reason,
    })
    .to_string()
}
