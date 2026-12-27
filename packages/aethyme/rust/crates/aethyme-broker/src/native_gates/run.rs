//! Running a job.

use super::*;

/// Execute the existing native submit gate engine, with the exact candidate
/// commit and raw baseline policy. Reopening a dispatched job never retries.
pub fn run(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    key: &RecordId,
) -> Result<Job, NativeGateError> {
    run_inner(store, owner, broker, key, false)
}

/// Dispatch only a prepared job. Historical completion never becomes fresh
/// gate authority; the existing prepared-to-dispatching CAS closes races.
pub fn run_fresh(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    key: &RecordId,
) -> Result<Job, NativeGateError> {
    run_inner(store, owner, broker, key, true)
}

fn run_inner(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    key: &RecordId,
    fresh: bool,
) -> Result<Job, NativeGateError> {
    let _archive_guard = crate::collaboration_gc::archive_use(store)?;
    let _response_guard = crate::collaboration_sensitive::response_use(store)?;
    let _authority = target::authorize(store, owner)?;
    let job = load(store, key)?;
    repository_binding(broker, &job.spec)?;
    if job.state == "prepared" && job.roots_released_ms.is_some() {
        return Err(NativeGateError::RootsReleased);
    }
    current(store, owner, &job.spec)?;
    match job.state.as_str() {
        "completed" if !fresh => return Ok(job),
        "completed" => return Err(NativeGateError::Unknown),
        "dispatching" | "unknown" => return Err(NativeGateError::Unknown),
        "prepared" => (),
        _ => return Err(NativeGateError::Mismatch),
    }
    let candidate = validate_source(store, owner, broker.repo_handle().root(), &job.spec)?;
    let p = policy(broker.repo_handle().root(), &commit(&candidate.base)?)?;
    if p.trust.policy_sha256 != job.spec.policy_sha256
        || p.gate_sha != job.spec.gate_config_sha256
        || p.graph_sha != job.spec.graph_config_sha256
        || p.prepare_sha != job.spec.preparation_sha256
    {
        return Err(NativeGateError::Mismatch);
    }
    require_explicit_trust(broker, &p.trust)?;
    broker.sync_gate_definitions(&p.gates)?;
    let checkout = Checkout::new(store, broker.repo_handle().root(), &job.spec)?;
    let changed = checkout
        .repo
        .gate_scope_changed_between(&candidate.base, &candidate.commit)?;
    current(store, owner, &job.spec)?;
    // One SQL predicate observes current target/wave and dispatches atomically.
    if store.connection().execute(
        "UPDATE local_native_gate_jobs SET state='dispatching' WHERE id=?1 AND state='prepared' AND roots_released_ms IS NULL AND EXISTS (SELECT 1 FROM local_targets WHERE target=?2 AND active_revision=?3 AND (phase='verifying' OR (phase='waiting_for_input' AND resume_phase='verifying'))) AND EXISTS (SELECT 1 FROM local_waves WHERE wave=?4 AND phase='verifying')",
        params![key.as_str(),job.spec.target,job.spec.revision,job.spec.wave],
    )? != 1
    {
        let released: bool = store.connection().query_row(
            "SELECT roots_released_ms IS NOT NULL FROM local_native_gate_jobs WHERE id=?1",
            [key.as_str()],
            |row| row.get(0),
        )?;
        if released {
            return Err(NativeGateError::RootsReleased);
        }
        return Err(NativeGateError::Unknown);
    }
    let started = Instant::now();
    let outcome = (|| -> Result<Value, NativeGateError> {
        let graph_checkout = Checkout::new(store, broker.repo_handle().root(), &job.spec)?;
        let graph =
            crate::graph_integrity::verify_disposable_checkout(&graph_checkout.repo, &p.graph);
        // Same gate engine used by merge.rs. No separate gate definitions,
        // runner, cache implementation, queue replay or promotion path.
        let main = broker.main_root_path();
        let storage = broker.storage_context().gate_storage_locations();
        let outcomes = crate::gates::run_affected_bounded_in(
            broker.store(),
            &main,
            &checkout.repo,
            &p.gates,
            &changed,
            Duration::from_secs(job.spec.execution_allowance_seconds),
            None,
            storage,
        )?;
        let status = if !p.present {
            "no_configuration"
        } else if outcomes.is_empty() {
            "no_gates_triggered"
        } else if outcomes.iter().all(|o| o.status == crate::GateStatus::Pass) {
            "passed"
        } else if outcomes
            .iter()
            .filter(|o| o.status != crate::GateStatus::Pass)
            .all(crate::gates::GateRunOutcome::is_host_fault)
        {
            "deferred"
        } else {
            "failed"
        };
        // A gate modifying source or metadata invalidates its observations.
        if checkout.repo.head_commit()? != candidate.commit
            || physical_snapshot(checkout.repo.root())?.id() != snapshot(&job.spec.subject)?
            || checkout
                .repo
                .working_tree_hash_at("native_gate_tree_hash")?
                != candidate.tree
        {
            return Err(NativeGateError::Mismatch);
        }
        Ok(
            json!({"profile":PROFILE,"status":status,"candidate":job.spec,"policy_sha256":p.trust.policy_sha256,
            "configured_gates":p.gates.len(),"selected_gates":outcomes.len(),"graph":graph,"gates":outcomes,
            "wall_ms":started.elapsed().as_millis(),"trusted_evidence":false,"provider_acceptance":false}),
        )
    })();
    match outcome {
        Ok(mut value) => {
            value["current_authority"] = json!(current(store, owner, &job.spec).is_ok());
            if store.connection().execute("UPDATE local_native_gate_jobs SET state='completed',observation=?2 WHERE id=?1 AND state='dispatching'",
                params![key.as_str(),serde_json::to_vec(&value)?])?!=1{return Err(NativeGateError::Unknown);}
            load(store, key)
        }
        Err(error) => {
            store.connection().execute("UPDATE local_native_gate_jobs SET state='unknown',observation=?2 WHERE id=?1 AND state='dispatching'",
                params![key.as_str(),serde_json::to_vec(&json!({"error":error.to_string(),"wall_ms":started.elapsed().as_millis()}))?])?;
            Err(error)
        }
    }
}
