//! Whether a repository enables the compile cache.

use super::*;

impl NodePolicy {
    pub(super) fn from_config_text(text: &str) -> Result<Self, String> {
        let value = text
            .parse::<toml::Value>()
            .map_err(|error| format!(".aethyme/config.toml is invalid: {error}"))?;
        let Some(section) = value.get("node") else {
            return Ok(Self::default());
        };
        section
            .clone()
            .try_into()
            .map_err(|error| format!("[node] is invalid: {error}"))
    }
}

/// Whether `main_root`'s repository wants the cache, read once per process
/// under the usual configuration trust rule. An unreadable or invalid file
/// keeps the default (counted).
fn enabled_for_repository(main_root: &Path) -> bool {
    let mut cached = POLICY_BY_ROOT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(enabled) = cached.get(main_root) {
        return *enabled;
    }
    let _span = crate::phase_telemetry::span("node_compile_cache_policy");
    let loaded = crate::merge::repository_config_checked(main_root)
        .map_err(|error| error.to_string())
        .and_then(|config| match config {
            Some((text, _)) => NodePolicy::from_config_text(&text),
            None => Ok(NodePolicy::default()),
        });
    let enabled = loaded
        .unwrap_or_else(|_| {
            crate::phase_telemetry::add("node_compile_cache_policy_invalid", Duration::ZERO);
            NodePolicy::default()
        })
        .compile_cache;
    cached.insert(main_root.to_path_buf(), enabled);
    enabled
}

/// Resolve `main_root`'s policy and remember it for the commands this
/// process spawns for `session_id`.
pub(crate) fn remember_for_session(session_id: i64, main_root: &Path) {
    let enabled = enabled_for_repository(main_root);
    ENABLED_FOR_SESSIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id, enabled);
}
