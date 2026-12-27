//! Recording preflight and storage failures.

use super::*;

/// Persist a broker-observed resource refusal that happened before a gate
/// command could start. Such rows are auditable but never reusable as verdicts.
pub(super) struct GatePreflightResourceFailure<'a> {
    pub(super) gate: &'a Gate,
    pub(super) tree: &'a str,
    pub(super) session_id: Option<i64>,
    pub(super) wait_duration_ms: i64,
    pub(super) log_path: &'a Path,
    pub(super) diagnostic: &'a str,
    pub(super) progress: &'a dyn GateProgressSink,
}

pub(super) fn record_gate_preflight_resource_failure(
    store: &mut BrokerStore,
    failure: GatePreflightResourceFailure<'_>,
) -> Result<GateRunOutcome, crate::broker::BrokerOpError> {
    let GatePreflightResourceFailure {
        gate,
        tree,
        session_id,
        wait_duration_ms,
        log_path,
        diagnostic,
        progress,
    } = failure;
    let message = format!("aethyme: gate {} did not start: {diagnostic}\n", gate.name);
    crate::warn_unrecorded(
        "write the gate preflight resource diagnostic",
        std::fs::write(log_path, message),
    );
    progress.report(&format!("gate {} could not start: {diagnostic}", gate.name));
    let log_path = preserve_failed_gate_log(log_path, GateStatus::Error);
    let run_id = store.record_gate_result(&NewGateResult {
        gate_name: gate.name.clone(),
        tree_hash: tree.to_string(),
        definition_hash: gate.definition_hash.clone(),
        status: GateStatus::Error,
        failure_class: Some(GateFailureClass::ResourceContention),
        exit_code: None,
        duration_ms: Some(0),
        wait_duration_ms: Some(wait_duration_ms),
        first_output_ms: None,
        output_bytes: Some(0),
        log_path: Some(log_path.to_string_lossy().into_owned()),
        session_id,
    })?;
    Ok(GateRunOutcome {
        gate: gate.name.clone(),
        run_id: Some(run_id),
        tree_hash: tree.to_string(),
        definition_hash: gate.definition_hash.clone(),
        cache_provenance: None,
        resource_lease: None,
        managed_cache: None,
        broker_database: None,
        status: GateStatus::Error,
        failure_class: Some(GateFailureClass::ResourceContention),
        cached: false,
        exit_code: None,
        duration_ms: Some(0),
        wait_duration_ms: Some(wait_duration_ms),
        first_output_ms: None,
        output_bytes: Some(0),
        log_path: Some(log_path.to_string_lossy().into_owned()),
        environment: GateEnvironment::default(),
        host_fault: true,
        environment_text_test_failure: false,
    })
}

/// Return an in-memory storage refusal without creating a gate log or pidfile.
/// Persist its bounded database row only when the independent DB probe passed;
/// the result is a host fault, not a gate verdict.
pub(super) fn gate_storage_resource_failure(
    store: &mut BrokerStore,
    gate: &Gate,
    tree: &str,
    session_id: Option<i64>,
    diagnostic: &str,
    database_refusal: Option<&str>,
    progress: &dyn GateProgressSink,
) -> Result<GateRunOutcome, crate::broker::BrokerOpError> {
    progress.report(&format!("gate {} could not start: {diagnostic}", gate.name));
    let run_id = if let Some(database_refusal) = database_refusal {
        progress.report(&format!(
            "Warning: gate {} storage refusal is unrecorded because {database_refusal}",
            gate.name
        ));
        None
    } else {
        Some(store.record_gate_result(&NewGateResult {
            gate_name: gate.name.clone(),
            tree_hash: tree.to_string(),
            definition_hash: gate.definition_hash.clone(),
            status: GateStatus::Error,
            failure_class: Some(GateFailureClass::ResourceContention),
            exit_code: None,
            duration_ms: Some(0),
            wait_duration_ms: Some(0),
            first_output_ms: None,
            output_bytes: None,
            log_path: None,
            session_id,
        })?)
    };
    Ok(GateRunOutcome {
        gate: gate.name.clone(),
        run_id,
        tree_hash: tree.to_string(),
        definition_hash: gate.definition_hash.clone(),
        cache_provenance: None,
        resource_lease: None,
        managed_cache: None,
        broker_database: None,
        status: GateStatus::Error,
        failure_class: Some(GateFailureClass::ResourceContention),
        cached: false,
        exit_code: None,
        duration_ms: Some(0),
        wait_duration_ms: Some(0),
        first_output_ms: None,
        output_bytes: None,
        log_path: None,
        environment: GateEnvironment::default(),
        host_fault: true,
        environment_text_test_failure: false,
    })
}

/// The gate-log note for a failing gate that ended with free disk or free
/// inodes below the floor a gate is admitted on, or `None` when the reading is
/// unknown or above both floors. Such a failure is recorded as resource
/// contention: never cached as a verdict, and a submission defers on it
/// instead of rejecting.
pub(super) fn starved_after_start(
    available_end: Option<crate::disk_headroom::DiskHeadroom>,
) -> Option<String> {
    let available = available_end?;
    let mut shortfalls = Vec::new();
    if available.bytes < crate::DEFAULT_GATE_HEADROOM_BYTES {
        shortfalls.push(format!(
            "free disk fell to {}, below the {} a gate is admitted on",
            crate::disk_headroom::format_gibibytes(available.bytes),
            crate::disk_headroom::format_gibibytes(crate::DEFAULT_GATE_HEADROOM_BYTES),
        ));
    }
    if let Some(inodes) = available.inodes
        && inodes < crate::disk_headroom::MIN_GATE_HEADROOM_INODES
    {
        shortfalls.push(format!(
            "free inodes fell to {inodes}, below the {} a gate is admitted on",
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
        ));
    }
    (!shortfalls.is_empty()).then(|| {
        format!(
            "aethyme: {} while this gate ran; the failure is host starvation, not a verdict on \
             the change. Free space (`aethyme broker gc plan`) and run the gate again\n",
            shortfalls.join(" and "),
        )
    })
}

pub(super) fn short_tree_hash(tree_hash: &str) -> &str {
    &tree_hash[..12.min(tree_hash.len())]
}
