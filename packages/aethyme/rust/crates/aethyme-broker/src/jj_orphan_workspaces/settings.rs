//! How many workspaces one pass may forget.

use super::*;

/// The lane's per-pass cap from one `[cleanup]` value: `None` is the
/// default, `false` and `0` are off.
pub(crate) fn parse_per_pass(value: Option<&toml::Value>) -> Result<usize, String> {
    match value {
        None | Some(toml::Value::Boolean(true)) => Ok(DEFAULT_PER_PASS),
        Some(toml::Value::Boolean(false)) => Ok(0),
        Some(toml::Value::Integer(cap)) if (0..=MAX_PER_PASS).contains(cap) => {
            Ok(usize::try_from(*cap).unwrap_or(0))
        }
        Some(_) => Err(format!(
            "[cleanup] {CONFIG_KEY} must be true, false or a whole number from 0 to {MAX_PER_PASS}"
        )),
    }
}

/// The configured per-pass cap; `0` (off) when the configuration cannot be
/// read, as the removal lanes treat an unreadable policy.
pub(crate) fn configured_per_pass(main_root: &Path) -> usize {
    let text = match crate::cleanup_config::cleanup_config_toml(main_root) {
        Ok(None) => return DEFAULT_PER_PASS,
        Ok(Some((_, text))) => text,
        Err(_) => return 0,
    };
    let Ok(root) = toml::from_str::<toml::Value>(&text) else {
        return 0;
    };
    parse_per_pass(
        root.get("cleanup")
            .and_then(|cleanup| cleanup.get(CONFIG_KEY)),
    )
    .unwrap_or(0)
}
