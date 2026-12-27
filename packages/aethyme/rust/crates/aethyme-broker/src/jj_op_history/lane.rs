//! The background lane.

use super::*;

impl crate::Broker {
    /// One bounded pass of the JJ operation-history rule. Cheap when not due:
    /// one meta read. Off with `[cleanup] prune_stale_git_litter = false` or
    /// `jj_operation_history_keep = 0`, and off the platforms where JJ's
    /// working-copy lock cannot be taken.
    pub(crate) fn run_jj_op_history_lane(&self) -> Option<TrimSummary> {
        if !cfg!(unix) || !crate::ref_backlog::enabled(self.main_root()) {
            return None;
        }
        let keep = keep_setting(self.main_root());
        if keep == 0 {
            return None;
        }
        let now = crate::clock::epoch_ms();
        let due = self
            .store_ref()
            .meta_get(DUE_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok())
            .is_none_or(|next| next <= now);
        if !due {
            return None;
        }
        let schedule = |gap: i64| {
            crate::warn_unrecorded(
                "schedule the JJ operation-history rule",
                self.store_ref()
                    .meta_set(DUE_KEY, &now.saturating_add(gap).to_string()),
            );
        };
        if !real_directory(&self.main_root().join(".jj").join("repo")) {
            schedule(IDLE_INTERVAL_MS);
            return None;
        }
        let _span = crate::phase_telemetry::span("jj_op_history_pass");
        let mut settings = Settings::new(keep, Mode::Apply);
        settings.abandon_allowed = self.concurrent_head_settled(now);
        let mut summary = run_pass(self.main_root(), &settings, Instant::now() + PASS_BUDGET);
        summary.at = now;
        if summary.abandon.as_deref() == Some("concurrent_head") {
            self.record_concurrent_head(now);
        }
        schedule(next_pass_gap(self.main_root(), &summary));
        attach_summary(&summary);
        crate::warn_unrecorded(
            "record the JJ operation-history summary",
            serde_json::to_string(&summary)
                .map_err(|error| error.to_string())
                .and_then(|text| {
                    self.store_ref()
                        .meta_set(SUMMARY_KEY, &text)
                        .map_err(|error| error.to_string())
                }),
        );
        Some(summary)
    }
}
