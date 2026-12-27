//! Loading the sync settings.

use super::*;

impl SyncConfig {
    pub(super) fn interval_ms(&self) -> Option<i64> {
        (self.auto_sync && self.sync_interval_minutes > 0).then(|| {
            i64::try_from(self.sync_interval_minutes.saturating_mul(60_000)).unwrap_or(i64::MAX)
        })
    }

    pub(super) fn threshold_ms(&self) -> i64 {
        i64::try_from(self.behind_threshold_hours.saturating_mul(3_600_000)).unwrap_or(i64::MAX)
    }

    pub(super) fn stuck_hold_ms(&self) -> i64 {
        i64::try_from(self.stuck_hold_hours.saturating_mul(3_600_000)).unwrap_or(i64::MAX)
    }
}

/// Read `[main_checkout]`. A missing file or table is the default; a key of
/// the wrong type keeps that key's default and is reported.
pub(crate) fn load_config(main_root: &Path) -> (SyncConfig, Option<String>) {
    let text = match aethyme_config::read_config_toml(
        &main_root.join(aethyme_config::CONFIG_DIR),
        "config",
    ) {
        Ok(Some((_, text))) => text,
        Ok(None) => return (SyncConfig::default(), None),
        Err(error) => return (SyncConfig::default(), Some(error.to_string())),
    };
    match toml::from_str::<toml::Value>(&text) {
        Ok(root) => parse_config(root.get("main_checkout")),
        Err(error) => (
            SyncConfig::default(),
            Some(format!("cannot parse .aethyme/config.toml: {error}")),
        ),
    }
}
