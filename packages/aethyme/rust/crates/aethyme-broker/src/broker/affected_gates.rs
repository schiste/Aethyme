//! What `gates affected` reports, with its phase timings.

/// Per-phase budget for the read-only `gates affected` inspection (#481).
pub(crate) const GATES_AFFECTED_PHASE_BUDGET_MS: u64 = 5_000;

/// Millisecond timings for each phase of `gates affected`.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct AffectedGatePhaseTimings {
    pub graph_read: u64,
    pub manifest: u64,
    pub selection: u64,
    /// The selection path deliberately does not acquire the graph-integrity
    /// slot, so this remains zero unless a future explicit lock is introduced.
    pub lock_wait: u64,
}

impl AffectedGatePhaseTimings {
    pub(super) fn over_budget_phases(&self) -> Vec<&'static str> {
        [
            ("graph_read", self.graph_read),
            ("manifest", self.manifest),
            ("selection", self.selection),
            ("lock_wait", self.lock_wait),
        ]
        .into_iter()
        .filter_map(|(phase, elapsed_ms)| {
            (elapsed_ms > GATES_AFFECTED_PHASE_BUDGET_MS).then_some(phase)
        })
        .collect()
    }
}

#[derive(Debug)]
pub(crate) struct AffectedGatesReport {
    pub selected_gates: Vec<(String, Option<String>)>,
    pub phase_timings_ms: AffectedGatePhaseTimings,
    pub phase_budget_ms: u64,
    pub over_budget_phases: Vec<&'static str>,
}
