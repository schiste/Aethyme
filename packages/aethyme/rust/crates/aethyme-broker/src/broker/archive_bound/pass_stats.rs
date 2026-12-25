//! Recording what one bound pass measured and removed.

use super::*;

impl PassStats {
    pub(super) fn record(&self) {
        if self.budget_stops > 0 {
            crate::phase_telemetry::add("recovery_archive_bound_budget_stop", Duration::ZERO);
        }
        if self.total_from_earlier_sizes {
            crate::phase_telemetry::add(
                "recovery_archive_bound_total_from_earlier_sizes",
                Duration::ZERO,
            );
        }
        if !self.total_known {
            crate::phase_telemetry::add("recovery_archive_bound_total_unknown", Duration::ZERO);
        }
        crate::phase_telemetry::attach(
            "recovery_archive_bound_pass",
            serde_json::json!({
                "listed": self.listed,
                "listing_skipped_by_budget": self.skipped_by_budget,
                "counted_from_earlier_size": self.counted_from_earlier_size,
                "walk_fell_back": self.walk_fell_back,
                "size_stale": self.size_stale,
                "listed_first": self.listed_first,
                "pool_absent": self.pool_absent,
                "size_unknown": self.size_unknown,
                "root_failures": self.root_failures,
                "total_known": self.total_known,
                "total_from_earlier_sizes": self.total_from_earlier_sizes,
                "size_cached": self.size_cached,
                "size_measured": self.size_measured,
                "size_skipped_by_budget": self.size_skipped_by_budget,
                "size_failed": self.size_failed,
                "landing_checks": self.landing_checks,
                "landing_unjudged": self.landing_unjudged,
                "proofs": self.proofs,
                "evicted": self.evicted,
                "proof_timeouts": self.proof_timeouts,
                "proof_failures": self.proof_failures,
                "proof_deferred_skipped": self.proof_deferred_skipped,
                "proof_retries": self.proof_retries,
                "proof_ms": self.proof_ms,
                "budget_stops": self.budget_stops,
            }),
        );
    }
}
