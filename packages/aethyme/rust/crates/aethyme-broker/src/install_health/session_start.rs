//! Collecting the warnings a session start shows.

use super::*;

/// Everything worth saying at the start of a session, in order of urgency.
///
/// Empty is the expected result on a healthy machine, and empty means the hook
/// prints nothing, which is what a turn boundary should normally cost.
pub fn session_start_warnings(now_unix_ms: i64) -> Vec<String> {
    session_start_warnings_with_build(now_unix_ms, None)
}

pub(crate) fn session_start_warnings_with_build(
    now_unix_ms: i64,
    running_build_banner: Option<&str>,
) -> Vec<String> {
    if disabled() {
        return Vec::new();
    }
    let mut warnings = Vec::new();
    // The local half first: it needs no network, it is always accurate, and a
    // split pair is a worse problem than being one release behind.
    let (pair, path_router_identity, path_router) = resolve_pair_with_router_identity();
    if let Some(warning) = pair_warning(&pair) {
        warnings.push(format!("Aethyme: {warning}"));
    }
    if let Some(warning) = running_process_warning(
        running_build_banner,
        path_router_identity.as_deref(),
        path_router.as_deref(),
    ) {
        warnings.push(format!("Aethyme: {warning}"));
    }
    if let Some(warning) =
        claude_plugin_warning_from_root(std::env::var_os(CLAUDE_PLUGIN_ROOT_ENVIRONMENT_VARIABLE))
    {
        warnings.push(format!("Aethyme: {warning}"));
    }
    match cached_release_warning(now_unix_ms) {
        Some(warning) => warnings.push(warning),
        None => prime_release_cache(now_unix_ms),
    }
    // An installer-managed pair then updates itself in the background; the
    // notice above stays accurate for every machine that cannot.
    crate::auto_update::maybe_start_background();
    warnings
}

fn disabled() -> bool {
    disabled_by(std::env::var(DISABLE_ENVIRONMENT_VARIABLE).ok().as_deref())
}

/// Split out from the environment read so the policy is testable: setting a
/// process-wide variable inside a test races every other test in the binary.
pub(super) fn disabled_by(value: Option<&str>) -> bool {
    value.is_some_and(|value| matches!(value.trim(), "0" | "off" | "false" | "no"))
}
