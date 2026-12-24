//! Running selections and their artifact use.

use super::*;

/// Shared executor for a pre-computed selection: cheap-first order (the
/// selection preserves `load_gates` sorting), tree-hash caching, one
/// process group per gate, fail-fast.
pub(super) fn run_selections(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    selections: Vec<Selection<'_>>,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    runtime: GateRuntimeContext<'_>,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    // This must precede cache lookup as well as execution: cached success
    // cannot certify a checkout with potentially missing gate inputs.
    checkout.require_complete_gate_checkout()?;
    let storage = runtime.storage.clone();
    run_selections_with_admission(
        store,
        main_root,
        checkout,
        selections,
        session_id,
        cache_policy,
        runtime,
        broker_database_storage_refusal,
        move |store, main_root, checkout, gate| {
            gate_storage_admission_refusal(store, main_root, checkout, gate, storage.clone())
        },
    )
}

/// Keeps both storage admission probes injectable for ordering regressions.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_selections_with_admission<CachedEventAdmission, GateAdmission>(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    selections: Vec<Selection<'_>>,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    runtime: GateRuntimeContext<'_>,
    database_write_admission: CachedEventAdmission,
    gate_admission: GateAdmission,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError>
where
    CachedEventAdmission: FnMut(&BrokerStore, &Path) -> Option<String>,
    GateAdmission: FnMut(&BrokerStore, &Path, &GitRepo, &Gate) -> Option<String>,
{
    run_selections_with_profile_capture(
        store,
        main_root,
        checkout,
        selections,
        session_id,
        cache_policy,
        runtime,
        database_write_admission,
        gate_admission,
        crate::gate_profile::ExecutionProfile::capture,
    )
}
