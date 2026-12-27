//! Running all or named gates.

use super::*;

/// Run every gate using the default storage paths and an injectable progress sink.
pub(crate) fn run_all_with_progress(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    progress: &dyn GateProgressSink,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    run_all_with_progress_in(
        store,
        main_root,
        checkout,
        gates,
        session_id,
        cache_policy,
        progress,
        GateStorageLocations::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_all_with_progress_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    progress: &dyn GateProgressSink,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    // Every gate, already cost-sorted by load_gates; `triggered_by` is
    // None because nothing was selected by a diff.
    let selections = gates
        .iter()
        .map(|gate| Selection {
            gate,
            triggered_by: None,
            owner_paths: Vec::new(),
        })
        .collect();
    run_selections(
        store,
        main_root,
        checkout,
        selections,
        session_id,
        cache_policy,
        GateRuntimeContext {
            fresh_checkout: false,
            slot_handoff: None,
            progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: None,
            comparison_base: None,
            storage,
        },
    )
}

/// Run one explicitly selected gate. Unlike affected selection, an exact
/// name is authoritative even when its path triggers do not match the diff.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_named(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    name: &str,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    run_named_in(
        store,
        main_root,
        checkout,
        gates,
        changed,
        name,
        session_id,
        cache_policy,
        GateStorageLocations::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_named_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    name: &str,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let gate = gates.iter().find(|gate| gate.name == name).ok_or_else(|| {
        crate::broker::BrokerOpError::UnknownGate {
            name: name.to_string(),
        }
    })?;
    let owner_paths = changed
        .iter()
        .filter(|path| gate.matches(path))
        .cloned()
        .collect();
    let progress = StderrGateProgressSink;
    run_selections(
        store,
        main_root,
        checkout,
        vec![Selection {
            gate,
            triggered_by: None,
            owner_paths,
        }],
        session_id,
        cache_policy,
        GateRuntimeContext {
            fresh_checkout: false,
            slot_handoff: None,
            progress: &progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: None,
            comparison_base: None,
            storage,
        },
    )
}
