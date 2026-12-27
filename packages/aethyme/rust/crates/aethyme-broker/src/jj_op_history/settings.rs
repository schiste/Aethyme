//! Reading how much operation history to keep.

use super::*;

impl Settings {
    pub(crate) fn new(keep: u64, mode: Mode) -> Self {
        Self {
            keep,
            min_age: MIN_AGE,
            cap: FILES_PER_PASS,
            recheck_every: RECHECK_EVERY,
            mode,
            remap_attempts: REMAP_ATTEMPTS,
            remap_gap: REMAP_RETRY_GAP,
            stranded_after: STRANDED_AFTER,
            advance_idle_after: advance::ADVANCE_IDLE_AFTER,
            guard: Guard::default(),
            abandon_allowed: true,
        }
    }

    pub(super) fn trigger(&self) -> u64 {
        self.keep.saturating_mul(2)
    }
}

/// `[cleanup] jj_operation_history_keep`: absent is [`DEFAULT_KEEP`], `0` is
/// off, otherwise between [`MIN_KEEP`] and [`MAX_KEEP`].
pub(crate) fn parse_keep(value: Option<&toml::Value>) -> Result<u64, String> {
    match value {
        None => Ok(DEFAULT_KEEP),
        Some(toml::Value::Integer(0)) => Ok(0),
        Some(toml::Value::Integer(keep)) if (MIN_KEEP..=MAX_KEEP).contains(keep) => {
            Ok(*keep as u64)
        }
        Some(_) => Err(format!(
            "[cleanup] {KEEP_CONFIG_KEY} must be 0 (off) or a whole number of operations between {MIN_KEEP} and {MAX_KEEP}"
        )),
    }
}

/// [`KEEP_CONFIG_KEY`] of the primary checkout's config. An unreadable or
/// invalid value turns the rule off (the cleanup policy loader reports it):
/// an unattended trim only runs when the setting is known.
pub(crate) fn keep_setting(main_root: &Path) -> u64 {
    (|| -> Result<u64, String> {
        let Some((path, text)) = crate::cleanup_config::cleanup_config_toml(main_root)
            .map_err(|error| error.to_string())?
        else {
            return parse_keep(None);
        };
        let root: toml::Value = toml::from_str(&text)
            .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
        parse_keep(
            root.get("cleanup")
                .and_then(|cleanup| cleanup.get(KEEP_CONFIG_KEY)),
        )
    })()
    .unwrap_or(0)
}
