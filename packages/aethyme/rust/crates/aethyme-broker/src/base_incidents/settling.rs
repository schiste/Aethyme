//! Settling incidents after gate runs.

use super::*;

/// Observe newly executed passing results only. Failure to update advisory
/// metadata must neither rewrite a gate result nor authorize cache reuse.
pub(crate) fn settle_after_gate_runs(
    store: &mut crate::BrokerStore,
    checkout: &crate::GitRepo,
    outcomes: &[crate::gates::GateRunOutcome],
) {
    if !outcomes
        .iter()
        .any(|o| !o.cached && o.status == crate::GateStatus::Pass && o.run_id.is_some())
    {
        return;
    }
    let records = match store.base_incidents() {
        Ok(records) => records
            .into_iter()
            .filter(|r| r.resolved_at.is_none())
            .collect::<Vec<_>>(),
        Err(error) => {
            eprintln!("[base-failure] Cannot reconcile incident registry: {error}");
            return;
        }
    };
    if records.is_empty() {
        return;
    }
    let (base, tree) = match current_base(checkout) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            eprintln!("[base-failure] Cannot establish fetched base for resolution: {error}");
            return;
        }
    };
    for record in records {
        let matching = outcomes.iter().find(|outcome| {
            !outcome.cached
                && outcome.status == crate::GateStatus::Pass
                && outcome.exit_code == Some(0)
                && outcome.tree_hash == tree
                && outcome.gate == record.gate_name
                && outcome.definition_hash == record.definition_hash
                && outcome
                    .cache_provenance
                    .as_ref()
                    .and_then(|p| p.execution_profile_digest.as_deref())
                    == Some(record.execution_profile_hash.as_str())
                && outcome
                    .run_id
                    .is_some_and(|id| id > record.confirmed_run_id)
        });
        if let Some(run) = matching.and_then(|outcome| outcome.run_id) {
            // The transaction rechecks the stored proof, chronology and
            // unresolved state. The outcome alone is never authority.
            match store.resolve_base_incident(record.id, run, &base, &tree) {
                Ok(_) => eprintln!(
                    "[base-failure] Incident {} resolved by passing base run {run}",
                    record.id
                ),
                Err(error) => eprintln!(
                    "[base-failure] Incident {} remains unconfirmed after passing run {run}: {error}",
                    record.id
                ),
            }
        }
    }
}
