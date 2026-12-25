//! The metric of an applied reclaim.

use super::*;

/// What one `reclaim apply` did, for its `reclaim.apply` metric row.
pub(super) struct ReclaimApplyMetric {
    pub(super) session_scoped: bool,
    /// The fresh scan hashed to the confirmed digest, so no saved review was
    /// needed.
    pub(super) exact_match: bool,
    pub(super) scan_ms: u64,
    /// The protections every candidate is re-proved against.
    pub(super) protection_ms: u64,
    /// Matching the digest and loading and verifying the saved review.
    pub(super) review_ms: u64,
    pub(super) removal_ms: u64,
    pub(super) candidates_scanned: usize,
    /// Paths the confirmed review marked reclaimable.
    pub(super) reviewed_reclaimable: usize,
    /// Reviewed paths no longer present or now kept.
    pub(super) withdrawn: usize,
}

impl ReclaimApplyMetric {
    /// Attach the row. `candidates` is what apply was handed (the fresh scan,
    /// narrowed to the review when one was used); `refused` names why apply
    /// stopped before removing anything.
    pub(super) fn record(
        &self,
        candidates: &[crate::ReclaimCandidate],
        outcome: Option<&crate::ReclaimOutcome>,
        refused: Option<&str>,
    ) {
        super::super::telemetry::set_command_metric_details(
            self.details(candidates, outcome, refused),
        );
    }

    pub(super) fn details(
        &self,
        candidates: &[crate::ReclaimCandidate],
        outcome: Option<&crate::ReclaimOutcome>,
        refused: Option<&str>,
    ) -> serde_json::Value {
        let removed = outcome.map_or(0, |outcome| outcome.removed.len());
        let skipped = outcome.map_or(0, |outcome| outcome.skipped.len());
        let mut counts = serde_json::Map::new();
        counts.insert("candidates".into(), self.candidates_scanned.into());
        counts.insert("reviewed".into(), self.reviewed_reclaimable.into());
        counts.insert("authorized".into(), count_reclaimable(candidates).into());
        counts.insert("removed".into(), removed.into());
        counts.insert("withdrawn".into(), self.withdrawn.into());
        counts.insert(
            "removal_failed".into(),
            skipped.saturating_sub(self.withdrawn).into(),
        );
        counts.insert(
            "not_reviewed".into(),
            outcome
                .map_or(0, |outcome| outcome.not_reviewed.len())
                .into(),
        );
        // Kept candidates by which protection kept them; the reasons
        // themselves can name paths and processes and stay out of the row.
        let mut kept = std::collections::BTreeMap::<&str, usize>::new();
        for candidate in candidates.iter().filter(|candidate| !candidate.reclaimable) {
            let class = crate::reclaim::kept_reason_class(&candidate.reason);
            *kept.entry(class).or_default() += 1;
        }
        for (class, count) in kept {
            counts.insert(format!("kept_{class}"), count.into());
        }
        serde_json::json!({
            "phase_timings_ms": {
                "scan": self.scan_ms,
                "protection": self.protection_ms,
                "review": self.review_ms,
                "removal": self.removal_ms,
            },
            "phase_counts": counts,
            "reclaim_apply": {
                "scope": if self.session_scoped { "session" } else { "root" },
                "review": if self.exact_match { "exact" } else { "saved_review" },
                "refused": refused,
                "reclaimed_bytes": outcome.map_or(0, |outcome| outcome.reclaimed_bytes),
            },
        })
    }
}
