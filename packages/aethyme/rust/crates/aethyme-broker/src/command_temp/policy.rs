//! The `[command_temp]` policy and what this process remembers of it.

use super::*;

impl CommandTempPolicy {
    /// The repository's policy, under the usual configuration trust rule.
    /// An unreadable or invalid file keeps the default (counted).
    pub(crate) fn load(main_root: &Path) -> Self {
        let _span = crate::phase_telemetry::span("command_temp_policy");
        let loaded = crate::merge::repository_config_checked(main_root)
            .map_err(|error| error.to_string())
            .and_then(|config| match config {
                Some((text, _)) => Self::from_config_text(&text),
                None => Ok(Self::default()),
            });
        loaded.unwrap_or_else(|_| {
            crate::phase_telemetry::add("command_temp_policy_invalid", Duration::ZERO);
            Self::default()
        })
    }

    pub(super) fn from_config_text(text: &str) -> Result<Self, String> {
        let value = text
            .parse::<toml::Value>()
            .map_err(|error| format!(".aethyme/config.toml is invalid: {error}"))?;
        let Some(section) = value.get("command_temp") else {
            return Ok(Self::default());
        };
        section
            .clone()
            .try_into()
            .map_err(|error| format!("[command_temp] is invalid: {error}"))
    }
}

/// Remember whether `session_id`'s repository wants command temp
/// directories, for commands this process spawns.
pub(crate) fn remember_enabled(session_id: i64, enabled: bool) {
    ENABLED_FOR_COMMANDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id, enabled);
}

/// Whether this process resolved the policy for `session_id` and it is on.
pub(crate) fn remembered_enabled(session_id: i64) -> bool {
    ENABLED_FOR_COMMANDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&session_id)
        .copied()
        .unwrap_or(false)
}
