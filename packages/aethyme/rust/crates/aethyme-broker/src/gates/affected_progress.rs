//! Affected gates with bounds and progress.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_affected_bounded_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    allowance: Duration,
    comparison_base: Option<&str>,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let progress = StderrGateProgressSink;
    run_selections(
        store,
        main_root,
        checkout,
        select_gates(gates, changed),
        None,
        CachePolicy::Bypass,
        GateRuntimeContext {
            fresh_checkout: false,
            slot_handoff: None,
            progress: &progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: Some(Instant::now() + allowance),
            comparison_base,
            storage,
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_affected_with_progress_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    session_id: Option<i64>,
    context: GateExecutionContext<'_>,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let selections = select_gates(gates, changed);
    run_selections(
        store,
        main_root,
        checkout,
        selections,
        session_id,
        context.cache_policy,
        GateRuntimeContext {
            fresh_checkout: false,
            slot_handoff: None,
            progress: context.progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: None,
            comparison_base: context.comparison_base,
            storage,
        },
    )
}

pub(crate) fn run_all_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let progress = StderrGateProgressSink;
    run_all_with_progress_in(
        store,
        main_root,
        checkout,
        gates,
        session_id,
        cache_policy,
        &progress,
        storage,
    )
}
