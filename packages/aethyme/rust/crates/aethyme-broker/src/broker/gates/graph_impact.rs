//! Graph impact reports and their evaluation.

use super::*;

impl Broker {
    /// Evaluate the read-only graph-impact contract for an exact revision and
    /// diff. This is intentionally independent from gate selection: callers
    /// receive provenance and conservative status, while repository-owned
    /// gate policy remains the only authority for mandatory checks.
    pub fn graph_impact_report(
        &mut self,
        revision: &str,
        changed_files: Vec<String>,
        mode: GraphImpactMode,
        budget: usize,
    ) -> Result<GraphImpactReport, BrokerOpError> {
        self.graph_impact_report_for_patch(revision, changed_files, None, mode, budget)
    }

    /// [`Self::graph_impact_report`] with an optional parsed unified patch,
    /// which adds the `changed_symbols` projection.
    pub fn graph_impact_report_for_patch(
        &mut self,
        revision: &str,
        changed_files: Vec<String>,
        patch: Option<&crate::ParsedPatch>,
        mode: GraphImpactMode,
        budget: usize,
    ) -> Result<GraphImpactReport, BrokerOpError> {
        let report =
            self.graph_impact_evaluate_for_patch(revision, changed_files, patch, mode, budget)?;
        self.store().append_event(
            crate::events::GRAPH_IMPACT_EVALUATED,
            None,
            Some(&crate::events::graph_impact_evaluated_payload(&report)),
        )?;
        Ok(report)
    }

    /// Evaluate graph impact without recording it, so a read-only broker
    /// snapshot can answer: [`Self::graph_impact_report`] is this plus the
    /// `graph.impact_evaluated` event.
    pub fn graph_impact_evaluate(
        &self,
        revision: &str,
        changed_files: Vec<String>,
        mode: GraphImpactMode,
        budget: usize,
    ) -> Result<GraphImpactReport, BrokerOpError> {
        self.graph_impact_evaluate_for_patch(revision, changed_files, None, mode, budget)
    }

    /// [`Self::graph_impact_evaluate`] with an optional parsed unified patch.
    pub fn graph_impact_evaluate_for_patch(
        &self,
        revision: &str,
        changed_files: Vec<String>,
        patch: Option<&crate::ParsedPatch>,
        mode: GraphImpactMode,
        budget: usize,
    ) -> Result<GraphImpactReport, BrokerOpError> {
        let resolved_revision =
            self.repo
                .resolve_ref(revision)
                .ok_or_else(|| BrokerOpError::GraphImpactInvalid {
                    reason: format!("revision {revision:?} does not resolve in this repository"),
                })?;
        crate::revision_bound_impact_report_for_patch(
            &self.main_root,
            revision,
            &resolved_revision,
            &changed_files,
            patch,
            mode,
            budget,
            self.graph_impact_provider.as_ref(),
        )
        .map_err(|error| BrokerOpError::GraphImpactInvalid {
            reason: error.to_string(),
        })
    }
}
