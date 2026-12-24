//! Running the affected gates.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_affected_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let progress = StderrGateProgressSink;
    run_affected_with_progress_in(
        store,
        main_root,
        checkout,
        gates,
        changed,
        session_id,
        GateExecutionContext {
            cache_policy,
            comparison_base: None,
            progress: &progress,
        },
        storage,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_affected_for_submit_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    comparison_base: &str,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    submit: Option<&crate::submit_progress::SubmitProgress>,
    storage: GateStorageLocations,
    slot_handoff: Option<&dyn VerificationSlotHandoff>,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let submit_progress = submit.map(|progress| SubmitGateProgressSink { progress });
    let progress: &dyn GateProgressSink = match &submit_progress {
        Some(progress) => progress,
        None => &StderrGateProgressSink,
    };
    // The verification slot was materialized from the merge commit just
    // before, and only the disabled graph check (which reads nothing) ran
    // in it since.
    run_selections(
        store,
        main_root,
        checkout,
        select_gates(gates, changed),
        session_id,
        cache_policy,
        GateRuntimeContext {
            progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: None,
            comparison_base: Some(comparison_base),
            storage,
            fresh_checkout: true,
            slot_handoff,
        },
    )
}

/// Warm reusable verdicts for an exact checkout without recording a
/// submission. Early work never replaces or cancels a foreground run.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_early_verification(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    selections: Vec<Selection<'_>>,
    session_id: i64,
    comparison_base: &str,
    deadline: Instant,
    progress: &dyn GateProgressSink,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    run_selections(
        store,
        main_root,
        checkout,
        selections,
        Some(session_id),
        CachePolicy::Use,
        GateRuntimeContext {
            fresh_checkout: true,
            slot_handoff: None,
            progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: Some(deadline),
            comparison_base: Some(comparison_base),
            storage,
        },
    )
}

/// Test adapter using default storage locations and a finite allowance.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_affected_bounded(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    allowance: Duration,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    run_affected_bounded_in(
        store,
        main_root,
        checkout,
        gates,
        changed,
        allowance,
        None,
        GateStorageLocations::default(),
    )
}
