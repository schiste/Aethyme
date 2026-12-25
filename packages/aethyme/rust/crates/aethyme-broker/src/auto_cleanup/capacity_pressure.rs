//! Measuring the checkouts against their limit.

use super::*;

impl Broker {
    /// Whether registered linked checkouts are at or above three quarters of
    /// `[worktrees] max_checkouts`. One `git worktree list`; skipped (false)
    /// when the pass is too short to afford it or the limit is disabled.
    ///
    /// A pass too short to list checkouts reads the count `broker start` or
    /// the background worker last recorded instead, while it is recent;
    /// without one it reports no pressure, as before.
    pub(crate) fn checkout_capacity_pressure(&self, deadline: Option<Instant>) -> bool {
        if deadline.is_some_and(|end| {
            end.saturating_duration_since(Instant::now()) < CAPACITY_PROBE_MIN_BUDGET
        }) {
            let recorded = self.recorded_checkout_usage(now_ms());
            crate::phase_telemetry::add(
                if recorded.is_some() {
                    "auto_cleanup_capacity_recorded"
                } else {
                    "auto_cleanup_capacity_unknown"
                },
                Duration::ZERO,
            );
            return recorded.is_some_and(|(count, maximum)| usage_under_pressure(count, maximum));
        }
        // A count the worker or `start` recorded moments ago, against the
        // same configured limit, answers without touching the filesystem.
        if let Some((count, maximum)) = self.fresh_recorded_checkout_usage(now_ms()) {
            crate::phase_telemetry::add("auto_cleanup_capacity_recorded", Duration::ZERO);
            return usage_under_pressure(count, maximum);
        }
        // Recording is left to `start` and the background worker: a pass
        // here may run while another writer holds the database and must not
        // wait on it. The count is one directory read, never a full listing.
        matches!(
            self.worktree_checkout_usage(),
            Ok(Some((count, maximum))) if usage_under_pressure(count, maximum)
        )
    }

    /// The recorded checkout count when it is at most
    /// [`CHECKOUT_USAGE_REUSE_MS`] old and was taken against the limit the
    /// configuration sets now.
    fn fresh_recorded_checkout_usage(&self, now: i64) -> Option<(usize, u32)> {
        let raw = self
            .store_ref()
            .meta_get(CHECKOUT_USAGE_KEY)
            .ok()
            .flatten()?;
        let usage = serde_json::from_str::<RecordedCheckoutUsage>(&raw).ok()?;
        let maximum = match crate::worktree_location::WorktreeLocationConfig::load(self.main_root())
        {
            Ok(Some(config)) => config.max_checkouts(),
            Ok(None) | Err(_) => {
                crate::worktree_location::WorktreeLocationConfig::default().max_checkouts()
            }
        };
        (usage.maximum == maximum
            && (0..=CHECKOUT_USAGE_REUSE_MS).contains(&now.saturating_sub(usage.at_ms)))
        .then_some((usage.count, usage.maximum))
    }

    /// The linked-checkout count from this repository's registrations alone
    /// (one directory read, never `git worktree list`), against the
    /// configured limit: `Some(None)` when the limit is disabled, `None`
    /// when the registrations cannot be read.
    pub(crate) fn registered_checkout_usage(&self) -> Option<Option<(usize, u32)>> {
        let maximum = self.configured_max_checkouts();
        if maximum == 0 {
            return Some(None);
        }
        self.registered_linked_checkout_count()
            .map(|count| Some((count, maximum)))
    }

    /// Remember a linked-checkout count for passes too short to list them.
    pub(crate) fn record_checkout_usage(&self, count: usize, maximum: u32) {
        let usage = RecordedCheckoutUsage {
            count,
            maximum,
            at_ms: now_ms(),
        };
        let text = serde_json::to_string(&usage).expect("serializing integers is infallible");
        crate::warn_unrecorded(
            "record the linked-checkout count",
            self.store_ref().meta_set(CHECKOUT_USAGE_KEY, &text),
        );
    }
}
