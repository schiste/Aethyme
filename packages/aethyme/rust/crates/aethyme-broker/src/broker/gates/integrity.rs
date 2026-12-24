//! Recording graph integrity.

use super::*;

impl Broker {
    pub(super) fn record_graph_integrity(
        &mut self,
        checkout: &GitRepo,
        session_id: Option<i64>,
    ) -> Result<(), BrokerOpError> {
        let policy = crate::GraphIntegrityPolicy::load(checkout.root())?;
        let enforced = policy.enforces_committed_fragments();
        if !enforced && crate::git::graph_verification_environment_refusal().is_none() {
            // Disabled authority emits no graph advice. Gates still hash the
            // live checkout for their own verification and cache identity.
            crate::phase_telemetry::add(
                "gate_graph_integrity_disabled_skip",
                std::time::Duration::ZERO,
            );
            return Ok(());
        }
        let outcome = if enforced {
            let worktree_root_plan = self.worktree_root_plan()?;
            crate::graph_integrity::verify_checkout_without_mutation_with_worktree_root_plan(
                &self.main_root,
                checkout,
                &policy,
                &worktree_root_plan,
            )?
        } else {
            crate::graph_integrity::verify_checkout_without_mutation(
                &self.main_root,
                checkout,
                &policy,
            )?
        };
        if outcome.enforced {
            self.store.append_event(
                crate::events::GRAPH_INTEGRITY_CHECKED,
                session_id,
                Some(&crate::events::graph_integrity_checked_payload(&outcome)),
            )?;
        }
        // Advice, never a refusal (#280, #292): the verdict is recorded above
        // and surfaced by `broker status` as `graph.stale` / `graph.unknown`.
        if let Some(advice) = outcome.advice() {
            eprintln!("[graph-integrity] {advice}");
        }
        Ok(())
    }
}
