//! Which scopes clean checkouts and when a pass must stop.

use super::*;

pub(in super::super) fn scope_runs_checkout_cleanup(scope: ArtifactSweepScope) -> bool {
    !matches!(
        scope,
        ArtifactSweepScope::FinishDrain
            | ArtifactSweepScope::AutomaticContinuation
            | ArtifactSweepScope::ClosedSession(_)
    )
}

pub(in super::super) fn foreground_checkout_cleanup_reserve(
    budget_ms: u64,
    scope: ArtifactSweepScope,
    auto_remove_enabled: bool,
) -> Duration {
    if !scope_runs_checkout_cleanup(scope) || !auto_remove_enabled {
        return Duration::ZERO;
    }
    let reserve_ms =
        (budget_ms / 2).min(AUTO_CHECKOUT_CLEANUP_FOREGROUND_RESERVE.as_millis() as u64);
    Duration::from_millis(reserve_ms)
}

#[derive(Debug, Clone, Copy)]
pub(in super::super) struct ArtifactSweepDeadlines {
    pub(in super::super) discovery: Instant,
    pub(in super::super) removal: Instant,
    pub(in super::super) checkout_cleanup: Instant,
}

pub(in super::super) fn artifact_sweep_deadlines(
    started_at: Instant,
    budget_ms: u64,
    checkout_cleanup_reserve: Duration,
    discovery_override: Option<Instant>,
    removal_override: Option<Instant>,
    checkout_cleanup_override: Option<Instant>,
) -> ArtifactSweepDeadlines {
    let budget_deadline = started_at + Duration::from_millis(budget_ms);
    let cache_deadline = budget_deadline
        .checked_sub(checkout_cleanup_reserve)
        .unwrap_or(started_at);
    let discovery = discovery_override.unwrap_or(cache_deadline);
    let removal = removal_override.unwrap_or(cache_deadline);
    // Keep the existing deadline override seam meaningful for tests. In
    // production, no override is supplied and checkout cleanup gets the
    // remainder of the original overall sweep budget.
    let checkout_cleanup =
        checkout_cleanup_override.unwrap_or_else(|| match (discovery_override, removal_override) {
            (None, None) => budget_deadline,
            (discovery, removal) => discovery
                .unwrap_or(budget_deadline)
                .min(removal.unwrap_or(budget_deadline)),
        });
    ArtifactSweepDeadlines {
        discovery,
        removal,
        checkout_cleanup,
    }
}
