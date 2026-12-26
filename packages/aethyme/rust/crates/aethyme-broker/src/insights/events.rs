//! Folding broker events into stages and outcomes.

use super::*;

/// The event kind that advances each stage, and the stage it advances.
///
/// `merge.externally_landed` counts as landing. The session's work reached the
/// default branch by some route, and excluding it would report the pipeline as
/// slower than it was by exactly the sessions a human rescued — the outcome
/// that matters most is the one a human had to step in for.
///
/// Rejection and supersession are recorded as *kinds* rather than stages: they
/// are how work stops, not how far it got, and [`Outcome`] is where they are
/// counted.
pub const STAGE_EVENTS: [(&str, Stage); 5] = [
    ("session.registered", Stage::Registered),
    ("merge.submitted", Stage::Submitted),
    ("merge.verified", Stage::Verified),
    ("merge.promoted", Stage::Landed),
    ("merge.externally_landed", Stage::Landed),
];

/// Event kinds that mark work stopping short of landing, and the outcome each
/// one implies for the session it belongs to.
pub const TERMINAL_FAILURE_EVENTS: [(&str, Outcome); 3] = [
    ("merge.rejected", Outcome::Rejected),
    ("merge.superseded", Outcome::Superseded),
    ("merge.conflict", Outcome::Conflicted),
];

/// Event prefixes the funnel reads. One query per prefix keeps each scan on an
/// index it can use; a single `IN` over every kind would not.
pub const STAGE_EVENT_PREFIXES: [&str; 5] = [
    "session.registered",
    "merge.",
    "pr.",
    "guard.out_of_lease_write",
    "lease.overlap",
];

/// The stage an event kind advances, if any.
pub fn stage_for_event(kind: &str) -> Option<Stage> {
    STAGE_EVENTS
        .iter()
        .find(|(name, _)| *name == kind)
        .map(|(_, stage)| *stage)
}

/// The outcome an event kind implies, if it is a stopping kind.
pub fn outcome_for_event(kind: &str) -> Option<Outcome> {
    TERMINAL_FAILURE_EVENTS
        .iter()
        .find(|(name, _)| *name == kind)
        .map(|(_, outcome)| *outcome)
}

/// Fold an event log into the per-session stage map and coordination counts.
///
/// The first timestamp of each kind wins. A session that submits, gets
/// rejected, and resubmits keeps its *first* submit time: the funnel measures
/// how long the first attempt took, and a later attempt that succeeded would
/// otherwise make the whole thing look faster than it was.
pub fn fold_events(events: &[crate::types::Event]) -> FoldedEvents {
    let mut stages: BTreeMap<i64, BTreeMap<Stage, i64>> = BTreeMap::new();
    let mut failures: BTreeMap<i64, BTreeMap<Outcome, i64>> = BTreeMap::new();
    let mut overlaps_warned = 0u64;
    let mut conflicts_caught_pre_gate = 0u64;
    let mut out_of_lease_writes = 0u64;

    for event in events {
        // Merge events carry a session id; the ones that do not (the
        // integration branch's own events) describe the branch, not a session.
        let Some(session_id) = event.session_id else {
            continue;
        };
        match event.kind.as_str() {
            "lease.overlap" => overlaps_warned += 1,
            "guard.out_of_lease_write" => out_of_lease_writes += 1,
            _ => {}
        }
        if let Some(stage) = stage_for_event(&event.kind) {
            stages
                .entry(session_id)
                .or_default()
                .entry(stage)
                .and_modify(|first| *first = (*first).min(event.ts))
                .or_insert(event.ts);
        }
        if let Some(outcome) = outcome_for_event(&event.kind) {
            // `merge.conflict` is counted both as a stopping outcome and as a
            // caught-pre-gate conflict: the first says what happened to the
            // session, the second says what the broker prevented.
            if outcome == Outcome::Conflicted {
                conflicts_caught_pre_gate += 1;
            }
            failures
                .entry(session_id)
                .or_default()
                .entry(outcome)
                .and_modify(|first| *first = (*first).min(event.ts))
                .or_insert(event.ts);
        }
    }

    FoldedEvents {
        stages,
        failures,
        overlaps_warned,
        conflicts_caught_pre_gate,
        out_of_lease_writes,
    }
}
