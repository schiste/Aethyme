//! Reading the liveness thresholds.

use super::*;

impl LeaseLivenessPolicy {
    /// Read like the other `[leases]` keys: committed config on the default
    /// branch, else the main checkout's file. A missing config or a negative
    /// threshold keeps the default; an unresolved or syntactically invalid
    /// config conservatively keeps gone leases blocking.
    pub fn load(main_root: &Path) -> Self {
        match crate::merge::repository_config_checked(main_root) {
            Ok(Some((text, _))) => match text.parse::<toml::Value>() {
                Ok(value) => Self::from_value(value),
                Err(_) => Self::with_unresolved_configuration(),
            },
            Ok(None) => Self::default(),
            Err(_) => Self::with_unresolved_configuration(),
        }
    }

    fn with_unresolved_configuration() -> Self {
        Self {
            stale_grace_ms: i64::MAX,
            ..Self::default()
        }
    }

    pub fn from_config_text(text: &str) -> Self {
        let Ok(value) = text.parse::<toml::Value>() else {
            return Self::default();
        };
        Self::from_value(value)
    }

    fn from_value(value: toml::Value) -> Self {
        let mut policy = Self::default();
        let minutes = |key: &str| {
            value
                .get("leases")
                .and_then(|leases| leases.get(key))
                .and_then(toml::Value::as_integer)
                .filter(|minutes| *minutes >= 0)
        };
        if let Some(idle) = minutes("idle_minutes") {
            policy.idle_ms = idle.saturating_mul(60_000);
        }
        if let Some(grace) = minutes("stale_grace_minutes") {
            policy.stale_grace_ms = grace.saturating_mul(60_000);
        }
        policy
    }
}
