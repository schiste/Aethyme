//! The configured unlink rate.

use super::*;

/// Configured unattended unlink rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnlinkRate {
    Limited(u32),
    /// `0` or `"unlimited"`: today's full-speed behaviour.
    Unlimited,
}

impl UnlinkRate {
    pub(super) fn limit(self) -> Option<u32> {
        match self {
            Self::Limited(rate) => Some(rate),
            Self::Unlimited => None,
        }
    }
}

/// Parse `[cleanup] unattended_unlinks_per_second`. Absent means the shipped
/// default; `0` and `"unlimited"` turn the limiter off.
pub(crate) fn parse_unlink_rate(value: Option<&toml::Value>) -> Result<UnlinkRate, String> {
    match value {
        None => Ok(UnlinkRate::Limited(DEFAULT_UNATTENDED_UNLINKS_PER_SECOND)),
        Some(toml::Value::Integer(0)) => Ok(UnlinkRate::Unlimited),
        Some(toml::Value::Integer(rate))
            if (1..=MAX_UNATTENDED_UNLINKS_PER_SECOND).contains(rate) =>
        {
            Ok(UnlinkRate::Limited(*rate as u32))
        }
        Some(toml::Value::String(text)) if text == "unlimited" => Ok(UnlinkRate::Unlimited),
        Some(_) => Err(format!(
            "[cleanup] {UNLINK_RATE_CONFIG_KEY} must be an integer between 0 (unlimited) and {MAX_UNATTENDED_UNLINKS_PER_SECOND}, or \"unlimited\""
        )),
    }
}

/// Read the rate from the primary checkout's `.aethyme/config.toml`. An
/// unreadable file keeps the conservative default rather than lifting the
/// limit, and the error is reported in the run summary.
pub(crate) fn load_unlink_rate(main_root: &Path) -> (UnlinkRate, Option<String>) {
    let loaded = (|| -> Result<UnlinkRate, String> {
        let Some((path, text)) = crate::cleanup_config::cleanup_config_toml(main_root)
            .map_err(|error| error.to_string())?
        else {
            return parse_unlink_rate(None);
        };
        let root: toml::Value = toml::from_str(&text)
            .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
        parse_unlink_rate(
            root.get("cleanup")
                .and_then(|cleanup| cleanup.get(UNLINK_RATE_CONFIG_KEY)),
        )
    })();
    match loaded {
        Ok(rate) => (rate, None),
        Err(error) => (
            UnlinkRate::Limited(DEFAULT_UNATTENDED_UNLINKS_PER_SECOND),
            Some(error.chars().take(160).collect()),
        ),
    }
}
