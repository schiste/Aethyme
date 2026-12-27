//! Which gates a change selects, and the advice that follows.

use super::*;

impl Broker {
    // ── gates (Phase 4) ───────────────────────────────────────────────

    /// Affected-gate selection for a session's current diff, without
    /// running anything (`gates affected [--why]`).
    pub fn affected_gates(
        &mut self,
        session_id: i64,
    ) -> Result<Vec<(String, Option<String>)>, BrokerOpError> {
        Ok(self.affected_gates_with_timings(session_id)?.selected_gates)
    }

    pub(crate) fn affected_gates_with_timings(
        &mut self,
        session_id: i64,
    ) -> Result<AffectedGatesReport, BrokerOpError> {
        let (_, gates, changed, mut phase_timings_ms) =
            self.gate_selection_inputs_with_timings(session_id)?;
        let selection_started = std::time::Instant::now();
        let selected_gates = crate::gates::select_gates(&gates, &changed)
            .into_iter()
            .map(|s| (s.gate.name.clone(), s.triggered_by))
            .collect();
        phase_timings_ms.selection = selection_started.elapsed().as_millis() as u64;
        let over_budget_phases = phase_timings_ms.over_budget_phases();

        Ok(AffectedGatesReport {
            selected_gates,
            phase_timings_ms,
            phase_budget_ms: GATES_AFFECTED_PHASE_BUDGET_MS,
            over_budget_phases,
        })
    }

    /// Advisory semantic gate-selection surface. The returned semantic
    /// suggestions are not used by [`Self::run_gates`], submit, or CI.
    pub fn semantic_gate_advice(
        &mut self,
        session_id: i64,
    ) -> Result<SemanticGateAdvice, BrokerOpError> {
        let (_, gates, changed) = self.gate_selection_inputs(session_id)?;
        let path_selected_gates = crate::gates::select_gates(&gates, &changed)
            .into_iter()
            .map(|selection| {
                let triggered_by = selection.triggered_by;
                let reason = if triggered_by.is_some() {
                    "path trigger"
                } else {
                    "always runs"
                };
                SemanticGateSelection {
                    gate: selection.gate.name.clone(),
                    triggered_by,
                    reason: reason.into(),
                    chain: None,
                }
            })
            .collect::<Vec<_>>();

        let lookup = self
            .graph_impact_provider
            .lookup(&GraphImpactQuery {
                repo_root: &self.main_root,
                changed_files: &changed,
                mode: GraphImpactMode::Calls,
                max_results: GRAPH_IMPACT_RESULT_LIMIT,
                max_depth: GRAPH_IMPACT_MAX_DEPTH,
                max_nodes: GRAPH_IMPACT_MAX_NODES,
            })
            .bounded(GRAPH_IMPACT_RESULT_LIMIT);
        let path_selected_names = path_selected_gates
            .iter()
            .map(|selection| selection.gate.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let semantic_suggested_gates = if lookup.status == GraphImpactStatus::Ready {
            crate::gates::select_gates(&gates, &lookup.impacted_paths)
                .into_iter()
                .filter(|selection| !path_selected_names.contains(selection.gate.name.as_str()))
                .map(|selection| {
                    let gate = selection.gate.name.clone();
                    let triggered_by = selection.triggered_by;
                    let chain = triggered_by.as_ref().and_then(|caller_file| {
                        lookup
                            .chains
                            .iter()
                            .find(|chain| &chain.caller_file == caller_file)
                            .map(|chain| SemanticGateSuggestionChain {
                                changed_file: chain.changed_file.clone(),
                                caller_file: chain.caller_file.clone(),
                                suggested_gate: gate.clone(),
                            })
                    });
                    SemanticGateSelection {
                        gate,
                        triggered_by,
                        reason: format!("incoming {} frontier", lookup.mode.label()),
                        chain,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let semantic = SemanticGateSource {
            provider: self.graph_impact_provider.name().into(),
            mode: lookup.mode,
            status: lookup.status,
            reason: lookup.explanation,
            graph_store_path: ".aethyme/graph_store.redb".into(),
            graph_fragments_path: ".aethyme/graph/".into(),
            impacted_paths: lookup.impacted_paths,
            chains: lookup.chains,
            result_limit: GRAPH_IMPACT_RESULT_LIMIT,
            frontier_max_depth: GRAPH_IMPACT_MAX_DEPTH,
            frontier_max_nodes: GRAPH_IMPACT_MAX_NODES,
            frontier_visited_nodes: lookup.visited_nodes,
            truncated: lookup.truncated,
        };

        let next_action = if path_selected_gates.is_empty() {
            "No path-triggered gates are selected; semantic suggestions are advisory and currently do not add enforced gates.".into()
        } else {
            format!(
                "Run `aethyme broker advanced gates run --session {session_id}` to execute the enforced path-triggered gates; treat semantic suggestions as hints only."
            )
        };

        Ok(SemanticGateAdvice {
            session_id,
            mode: "advisory".into(),
            enforced: false,
            changed_files: changed,
            path_selected_gates,
            semantic_suggested_gates,
            semantic,
            next_action,
        })
    }
}
