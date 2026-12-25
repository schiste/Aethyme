//! Running the rules that are due.

use super::*;

impl crate::Broker {
    /// One bounded pass of the ref-backlog lane. Cheap when nothing is due:
    /// two meta reads. Never fetches.
    pub(crate) fn run_ref_backlog_lane(&self) -> Option<RefBacklogSummary> {
        if !enabled(self.main_root()) {
            return None;
        }
        let now = crate::clock::epoch_ms();
        let due = |key: &str| {
            self.store_ref()
                .meta_get(key)
                .ok()
                .flatten()
                .and_then(|text| text.parse::<i64>().ok())
                .is_none_or(|next| next <= now)
        };
        let remote_due = due(REMOTE_PRUNE_DUE_KEY);
        let pack_tmp_due = due(PACK_TMP_DUE_KEY);
        let index_tmp_due = due(INDEX_TMP_DUE_KEY);
        let aethyme_due = due(AETHYME_REFS_DUE_KEY);
        if !remote_due && !pack_tmp_due && !index_tmp_due && !aethyme_due {
            return None;
        }
        let _span = crate::phase_telemetry::span("ref_backlog_pass");
        let deadline = Instant::now() + PASS_BUDGET;
        let mut summary = RefBacklogSummary {
            at: now,
            ..RefBacklogSummary::default()
        };
        if remote_due {
            let (rule, gap) = self.prune_remote_tracking_refs(REMOTE_REFS_PER_PASS, deadline);
            summary.remote_tracking = rule;
            crate::warn_unrecorded(
                "schedule the remote-tracking prune",
                self.store_ref()
                    .meta_set(REMOTE_PRUNE_DUE_KEY, &now.saturating_add(gap).to_string()),
            );
        }
        if pack_tmp_due {
            summary.pack_tmp = self.remove_stale_pack_temp_files();
            crate::warn_unrecorded(
                "schedule the pack temp file rule",
                self.store_ref().meta_set(
                    PACK_TMP_DUE_KEY,
                    &now.saturating_add(PACK_TMP_INTERVAL_MS).to_string(),
                ),
            );
        }
        if index_tmp_due {
            summary.index_tmp = self.remove_stale_index_files();
            crate::warn_unrecorded(
                "schedule the private index file rule",
                self.store_ref().meta_set(
                    INDEX_TMP_DUE_KEY,
                    &now.saturating_add(PACK_TMP_INTERVAL_MS).to_string(),
                ),
            );
        }
        if aethyme_due {
            let (report, gap) = self.expire_aethyme_refs();
            summary.aethyme_refs = report;
            crate::warn_unrecorded(
                "schedule the Aethyme refs rule",
                self.store_ref()
                    .meta_set(AETHYME_REFS_DUE_KEY, &now.saturating_add(gap).to_string()),
            );
        }
        attach_summary(&summary);
        crate::warn_unrecorded(
            "record the ref-backlog summary",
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
