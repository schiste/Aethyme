//! Counters and reports.

use super::*;

impl Broker {
    pub(super) fn remote_branch_totals(&self) -> CleanupTotals {
        let store = self.store_ref();
        let mut totals = CleanupTotals::default();
        for (outcome, reason, count) in store.remote_branch_decision_counts().unwrap_or_default() {
            match outcome.as_str() {
                "deleted" => totals.deleted += count,
                "absent" => totals.absent += count,
                "failed" => totals.failed += count,
                _ => *totals.kept_by_reason.entry(reason).or_default() += count,
            }
        }
        let counter = |key: &str| {
            store
                .meta_get(key)
                .ok()
                .flatten()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0)
        };
        totals.retargets = counter(META_RETARGETS);
        totals.retargets_skipped = counter(META_RETARGETS_SKIPPED);
        totals.failures = counter(META_FAILURES);
        totals
    }

    pub(super) fn add_to_counter(&mut self, key: &str, by: u64) {
        if by == 0 {
            return;
        }
        let current = self
            .store_ref()
            .meta_get(key)
            .ok()
            .flatten()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        crate::warn_unrecorded(
            "count a remote branch cleanup outcome",
            self.store()
                .meta_set(key, &current.saturating_add(by).to_string()),
        );
    }

    pub(super) fn empty_cleanup_report(
        &self,
        policy: RemoteBranchPolicy,
        applied: bool,
    ) -> RemoteBranchCleanupReport {
        RemoteBranchCleanupReport {
            schema: "aethyme.remote-branch-cleanup/v1",
            enabled: policy.delete_merged,
            applied,
            repository: None,
            backlog: self
                .store_ref()
                .remote_branch_cleanup_backlog()
                .unwrap_or(0),
            scan_per_run: policy.scan_per_run,
            max_deletions_per_run: policy.max_deletions_per_run,
            items: Vec::new(),
            outcomes: BTreeMap::new(),
            kept_by_reason: BTreeMap::new(),
            totals: self.remote_branch_totals(),
            skipped: None,
            stopped: None,
            next_action: None,
        }
    }
}
