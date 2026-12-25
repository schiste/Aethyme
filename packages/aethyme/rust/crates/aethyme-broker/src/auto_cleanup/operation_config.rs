//! Abandoned-operation and recovery-archive settings.

use super::*;

/// `[cleanup] abandoned_operation_after_hours`: a merge, rebase, cherry-pick,
/// revert or bisect left in progress in a closed session's checkout longer
/// than this is archived (state, index and changed files) and the checkout
/// retired.
pub(crate) const ABANDONED_OPERATION_CONFIG_KEY: &str = "abandoned_operation_after_hours";

/// The default of [`ABANDONED_OPERATION_CONFIG_KEY`].
pub(crate) const DEFAULT_ABANDONED_OPERATION_AFTER_HOURS: i64 = 24;

pub(super) const MAX_ABANDONED_OPERATION_AFTER_HOURS: i64 = 24 * 365;

/// Parse [`ABANDONED_OPERATION_CONFIG_KEY`]; absent is the default.
pub(crate) fn parse_abandoned_operation_after_hours(
    value: Option<&toml::Value>,
) -> Result<i64, String> {
    match value {
        None => Ok(DEFAULT_ABANDONED_OPERATION_AFTER_HOURS),
        Some(toml::Value::Integer(hours))
            if (1..=MAX_ABANDONED_OPERATION_AFTER_HOURS).contains(hours) =>
        {
            Ok(*hours)
        }
        Some(_) => Err(format!(
            "[cleanup] {ABANDONED_OPERATION_CONFIG_KEY} must be a whole number of hours between 1 and {MAX_ABANDONED_OPERATION_AFTER_HOURS}"
        )),
    }
}

/// `[cleanup] recovery_archive_bound_gib`: the most this repository's
/// recovery archives (both archive directories) may hold together, in GiB;
/// `0` turns the bound off. Over it, the oldest archives whose content has
/// fully landed are removed first; an archive holding work that exists
/// nowhere else is never removed for size (advice instead).
pub(crate) const RECOVERY_ARCHIVE_BOUND_CONFIG_KEY: &str = "recovery_archive_bound_gib";

/// The default of [`RECOVERY_ARCHIVE_BOUND_CONFIG_KEY`].
pub(crate) const DEFAULT_RECOVERY_ARCHIVE_BOUND_GIB: i64 = 20;

const MAX_RECOVERY_ARCHIVE_BOUND_GIB: i64 = 1 << 20;

/// Parse [`RECOVERY_ARCHIVE_BOUND_CONFIG_KEY`]; absent is the default.
pub(crate) fn parse_recovery_archive_bound_gib(value: Option<&toml::Value>) -> Result<i64, String> {
    match value {
        None => Ok(DEFAULT_RECOVERY_ARCHIVE_BOUND_GIB),
        Some(toml::Value::Integer(gib)) if (0..=MAX_RECOVERY_ARCHIVE_BOUND_GIB).contains(gib) => {
            Ok(*gib)
        }
        Some(_) => Err(format!(
            "[cleanup] {RECOVERY_ARCHIVE_BOUND_CONFIG_KEY} must be a whole number of GiB between 0 and {MAX_RECOVERY_ARCHIVE_BOUND_GIB}"
        )),
    }
}

/// [`RECOVERY_ARCHIVE_BOUND_CONFIG_KEY`] of the primary checkout's config,
/// in bytes (`0`: off). An unreadable or invalid value keeps the default
/// (the cleanup policy loader reports it).
pub(crate) fn recovery_archive_bound_bytes(main_root: &Path) -> u64 {
    let gib = (|| -> Result<i64, String> {
        let Some((path, text)) = crate::cleanup_config::cleanup_config_toml(main_root)
            .map_err(|error| error.to_string())?
        else {
            return parse_recovery_archive_bound_gib(None);
        };
        let root: toml::Value = toml::from_str(&text)
            .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
        parse_recovery_archive_bound_gib(
            root.get("cleanup")
                .and_then(|cleanup| cleanup.get(RECOVERY_ARCHIVE_BOUND_CONFIG_KEY)),
        )
    })()
    .unwrap_or(DEFAULT_RECOVERY_ARCHIVE_BOUND_GIB);
    u64::try_from(gib).unwrap_or(0).saturating_mul(1 << 30)
}
