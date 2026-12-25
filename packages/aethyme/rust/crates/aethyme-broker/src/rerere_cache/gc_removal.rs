//! Handing the cache to `git rerere gc`.

use super::*;

/// Git's own rule: `git rerere gc` prunes resolved entries older than
/// `gc.rerereResolved` (60 days) and unresolved ones older than
/// `gc.rerereUnresolved` (15 days).
pub(crate) fn gc_with_git(root: &Path, cache: &Path, budget: Duration) -> RuleSummary {
    let _span = crate::phase_telemetry::span("rerere_cache_git_gc");
    let before = count_entries(cache);
    let mut rule = pass_summary();
    rule.examined = before;
    if let Err(error) = crate::ref_backlog::run_git(root, &["rerere", "gc"], None, budget) {
        rule.skip("rerere_gc_failed");
        crate::warn_unrecorded("run git rerere gc", Err::<(), _>(error));
    }
    rule.removed = before.saturating_sub(count_entries(cache));
    rule
}

pub(super) fn pass_summary() -> RuleSummary {
    RuleSummary {
        ran: true,
        ..RuleSummary::default()
    }
}
