//! The counts of one rule, and the setting that turns the lane off.

use super::*;

impl RuleSummary {
    pub(crate) fn keep(&mut self, reason: &'static str) {
        *self.kept_by_reason.entry(reason.to_string()).or_default() += 1;
    }

    pub(crate) fn skip(&mut self, why: &str) {
        self.skipped = Some(why.to_string());
    }
}

/// `[cleanup] prune_stale_git_litter` (default true).
pub(crate) fn enabled(main_root: &std::path::Path) -> bool {
    let Ok(Some((_, text))) = crate::cleanup_config::cleanup_config_toml(main_root) else {
        return true;
    };
    toml::from_str::<toml::Value>(&text)
        .ok()
        .and_then(|root| {
            root.get("cleanup")
                .and_then(|cleanup| cleanup.get(crate::auto_cleanup::PRUNE_STALE_GIT_LITTER_KEY))
                .and_then(toml::Value::as_bool)
        })
        .unwrap_or(true)
}
