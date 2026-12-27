//! Reading the recorded checkout usage.

use super::*;

impl Broker {
    /// The recorded linked-checkout count and limit, when recent.
    pub(super) fn recorded_checkout_usage(&self, now: i64) -> Option<(usize, u32)> {
        let raw = self
            .store_ref()
            .meta_get(CHECKOUT_USAGE_KEY)
            .ok()
            .flatten()?;
        let usage = serde_json::from_str::<RecordedCheckoutUsage>(&raw).ok()?;
        let age = now.saturating_sub(usage.at_ms);
        (0..=CHECKOUT_USAGE_MAX_AGE_MS)
            .contains(&age)
            .then_some((usage.count, usage.maximum))
    }

    /// `[worktrees] max_checkouts` as configured now (the default when the
    /// configuration is missing or invalid); 0 when the limit is disabled.
    pub(crate) fn configured_max_checkouts(&self) -> u32 {
        match crate::worktree_location::WorktreeLocationConfig::load(self.main_root()) {
            Ok(Some(config)) => config.max_checkouts(),
            Ok(None) | Err(_) => {
                crate::worktree_location::WorktreeLocationConfig::default().max_checkouts()
            }
        }
    }

    /// Whether the recorded count shows capacity pressure against the limit
    /// configured now: a count recorded against another limit, or with the
    /// limit since disabled, is not pressure. The worker's removal trigger
    /// uses it, so a stale count never labels a slice `pressure`.
    pub(crate) fn recorded_checkout_capacity_pressure_at_current_limit(&self) -> bool {
        let configured = self.configured_max_checkouts();
        self.recorded_checkout_usage(now_ms())
            .is_some_and(|(count, maximum)| {
                maximum == configured && usage_under_pressure(count, maximum)
            })
    }

    /// Whether the recorded count shows capacity pressure, without listing
    /// checkouts: cheap enough for a broker open deciding whether to wake
    /// the background worker.
    pub(crate) fn recorded_checkout_capacity_pressure(&self) -> bool {
        self.recorded_checkout_usage(now_ms())
            .is_some_and(|(count, maximum)| usage_under_pressure(count, maximum))
    }
}
