//! A rate given explicitly.

use super::*;

/// `[cleanup] unattended_unlinks_per_second` only when the repository's
/// configuration sets it to a limit. Absent (the shipped default),
/// unlimited, invalid or unreadable all give `None`: the checkout trash
/// deleter uses an explicit setting as the ceiling of its paced modes and
/// never mistakes the default for one.
pub(crate) fn explicit_unlink_limit(main_root: &Path) -> Option<u32> {
    let (_, text) = crate::cleanup_config::cleanup_config_toml(main_root).ok()??;
    let root: toml::Value = toml::from_str(&text).ok()?;
    explicit_unlink_limit_in(&root)
}

/// [`explicit_unlink_limit`] on a parsed configuration.
pub(crate) fn explicit_unlink_limit_in(root: &toml::Value) -> Option<u32> {
    let value = root.get("cleanup")?.get(UNLINK_RATE_CONFIG_KEY)?;
    parse_unlink_rate(Some(value)).ok()?.limit()
}
