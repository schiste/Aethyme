//! Persisting and reading pass reports.

use super::*;

impl Broker {
    pub(crate) fn record_auto_cleanup_report(
        &mut self,
        report: &AutoCleanupReport,
    ) -> Result<(), BrokerOpError> {
        let mut stored = report.clone();
        stored.assign_kept_codes();
        // The capacity slice keeps its own key; the report only shows it.
        stored.capacity_removal = None;
        // A pass whose removal lane judged no checkout (a broker open's
        // inline sliver, the retirement-only worker) must not erase the last
        // removal verdicts: carry them so `status` and `gc plan` keep
        // showing what holds each closed checkout.
        let removal_judged = stored.lanes.is_some_and(|lanes| lanes.removal_examined > 0)
            || !stored.removed.is_empty()
            || !stored.kept.is_empty();
        let retirement_judged = stored.landed_sessions_examined > 0
            || stored.sessions_retired > 0
            || stored.abandonment_sessions_examined > 0;
        if (!removal_judged || !retirement_judged)
            && let Some(previous) = self.last_auto_cleanup_report()
        {
            let previous_has_counts = previous.landed_sessions_examined > 0
                || previous.abandonment_sessions_examined > 0
                || !previous.sessions_closed_by_reason.is_empty();
            if !retirement_judged && previous_has_counts {
                stored.carry_retirement_counts(&previous);
            }
            if !removal_judged {
                stored.kept = previous.kept;
            }
        }
        if stored.blocked_by_ignored.is_empty() {
            let memo = self.store().meta_get(KEEP_MEMO_KEY)?;
            stored.blocked_by_ignored = blocked_by_ignored_from_meta(memo.as_deref());
        }
        let text = serde_json::to_string(&stored).unwrap_or_default();
        self.store().meta_set(AUTO_CLEANUP_LAST_REPORT_KEY, &text)?;
        Ok(())
    }

    /// The last auto-cleanup report, for `status` and `gc plan`, with the
    /// background worker's last capacity removal slice attached.
    pub fn last_auto_cleanup_report(&mut self) -> Option<AutoCleanupReport> {
        let mut report: AutoCleanupReport = self
            .store()
            .meta_get(AUTO_CLEANUP_LAST_REPORT_KEY)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())?;
        report.capacity_removal = self.last_capacity_removal_slice();
        Some(report)
    }

    /// The background worker's last capacity removal slice, from its own
    /// meta key.
    pub fn last_capacity_removal_slice(&mut self) -> Option<CapacityRemovalSlice> {
        self.store()
            .meta_get(CAPACITY_REMOVAL_SLICE_KEY)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
    }

    pub(crate) fn record_capacity_removal_slice(
        &mut self,
        slice: &CapacityRemovalSlice,
    ) -> Result<(), BrokerOpError> {
        let text = serde_json::to_string(slice).expect("serializing the slice is infallible");
        self.store().meta_set(CAPACITY_REMOVAL_SLICE_KEY, &text)?;
        Ok(())
    }
}
