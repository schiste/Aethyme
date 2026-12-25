//! Deciding whether a build is due.

use super::*;

/// Decide whether a build is due. Cheap: one `CURRENT` read, the tracking ref,
/// and (only when throttled) one `diff-tree`.
pub fn plan(locator: &Locator, now_ms: i64, force: bool) -> Decision {
    let _span = phase_telemetry::span("main_graph_plan");
    let Some((_, commit)) = tracking(&locator.repo) else {
        return Decision::NoTrackingRef;
    };
    let current = MainGraph::resolve_root(&locator.root).ok().flatten();
    if force {
        return Decision::Build;
    }
    let Some(current) = current else {
        return backoff_or(locator, now_ms, Decision::Build);
    };
    if current.meta.commit == commit {
        return Decision::UpToDate;
    }
    let state = load_state(&locator.root);
    if now_ms < state.next_attempt_ms {
        return Decision::Backoff;
    }
    let age_ms = now_ms.saturating_sub(current.meta.built_at_ms);
    if age_ms < i64::try_from(MIN_REBUILD_INTERVAL.as_millis()).unwrap_or(i64::MAX) {
        return match changed_file_count(&locator.main_root, &current.meta.commit, &commit) {
            Some(count) if count <= OVERLAY_CAP => Decision::Throttled,
            _ => Decision::Build,
        };
    }
    Decision::Build
}

fn backoff_or(locator: &Locator, now_ms: i64, otherwise: Decision) -> Decision {
    if now_ms < load_state(&locator.root).next_attempt_ms {
        Decision::Backoff
    } else {
        otherwise
    }
}
