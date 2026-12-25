//! Running the lane under its lifecycle lock.

use super::*;

impl crate::Broker {
    /// One bounded slice of the merged-branch lane. Never fetches.
    pub(crate) fn run_merged_branch_lane(&self) -> MergedBranchSummary {
        self.run_merged_branch_lane_with(&mut || {})
    }

    /// [`Self::run_merged_branch_lane`] with a hook that runs after the
    /// unlocked listing and before the lifecycle claim (tests).
    pub(crate) fn run_merged_branch_lane_with(
        &self,
        after_listing: &mut dyn FnMut(),
    ) -> MergedBranchSummary {
        let _span = crate::phase_telemetry::span("merged_branches_slice");
        let now = crate::clock::epoch_ms();
        let previous = self
            .store_ref()
            .meta_get(SUMMARY_KEY)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str::<MergedBranchSummary>(&text).ok())
            .unwrap_or_default();
        let mut summary = MergedBranchSummary {
            at: now,
            deleted_total: previous.deleted_total,
            ..MergedBranchSummary::default()
        };
        let skipped = |summary: &mut MergedBranchSummary, why: &str| {
            crate::phase_telemetry::add("merged_branches_skipped", Duration::ZERO);
            summary.skipped = Some(why.to_string());
        };
        if !enabled(self.main_root()) {
            skipped(&mut summary, "disabled");
        } else {
            match self.merged_branch_slice(&mut summary, after_listing) {
                Ok(()) => {}
                Err(why) => skipped(&mut summary, why),
            }
        }
        crate::warn_unrecorded(
            "record the merged-branch summary",
            serde_json::to_string(&summary)
                .map_err(|error| error.to_string())
                .and_then(|text| {
                    self.store_ref()
                        .meta_set(SUMMARY_KEY, &text)
                        .map_err(|error| error.to_string())
                }),
        );
        summary
    }
}
