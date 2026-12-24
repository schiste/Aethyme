//! The entry points that drive a target.

use super::*;

/// Consume arrivals admitted to the current immutable target revision and
/// execute one wave using existing gate, build, verifier and provider adapters.
/// No callbacks or public receipt can supply the verification/acceptance proof.
/// A dispatch journal is written before composition; any interruption remains
/// unknown and holds its reservations rather than rerunning the workload.
#[allow(clippy::too_many_arguments)]
pub fn drive(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    executor: &DockerExecutor,
    permit: &ProducerPermit,
    policy: &DrivePolicy,
    cancel: &AtomicBool,
    now_ms: i64,
) -> Result<DriveResult, ControllerError> {
    drive_until(
        store, owner, broker, carrier, executor, permit, policy, cancel, now_ms, None, None,
    )
}

/// The service supplies its frozen absolute expiry; admission cannot extend it.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn drive_until(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    executor: &DockerExecutor,
    permit: &ProducerPermit,
    policy: &DrivePolicy,
    cancel: &AtomicBool,
    now_ms: i64,
    appointment_deadline: Option<i64>,
    destination: Option<&super::super::bare_destination::BareDestination>,
) -> Result<DriveResult, ControllerError> {
    policy.validate()?;
    let deadline_ms = dispatch_deadline(clock()?, policy.max_wall_ms, appointment_deadline)?;
    if let Some(destination) = destination {
        carrier.check()?;
        destination.revalidate()?;
    }
    if cancel.load(Ordering::SeqCst) || clock()? >= deadline_ms {
        return Err(ControllerError::Mismatch);
    }
    let admission = admit_before_deadline(
        store,
        owner,
        policy.wave_policy,
        now_ms,
        deadline_ms,
        cancel,
    )?;
    let active = match admission {
        wave::Admission::Frozen(w) | wave::Admission::Existing(w) => w,
        other => return Ok(DriveResult::Waiting(Box::new(other))),
    };
    // Revalidate and persist the dispatch record in one short, correctly
    // ordered guard scope. The external native/build/verify/Git work below
    // runs with no authority or archive flock held; each effect reacquires its
    // own current-epoch guard through `check` and its operation API.
    let spec = {
        let archive_guard = archive_use(store)?;
        let response_guard = crate::collaboration_sensitive::response_use(store)?;
        let authority_guard = target::authorize(store, owner)?;
        if cancel.load(Ordering::SeqCst) || clock()? >= deadline_ms {
            return Err(ControllerError::Mismatch);
        }
        let revision =
            RecordId::parse(&active.spec.revision).map_err(|_| ControllerError::Mismatch)?;
        let pinned = target::load_revision_under_response(store, &revision, &response_guard)?;
        if pinned.target != owner.target()
            || pinned.issuer != owner.issuer()
            || permit.policy().record()?.id().as_str() != pinned.spec.acceptance_policy
            || policy.execution.harness != permit.policy().harness
            || policy.execution.assertion_inventory != permit.policy().inventory
            || policy.execution.verify != permit.policy().command
            || policy.execution.profile.runtime_profile != executor.runtime().id()
            || policy.execution.profile.verifier_image != permit.policy().image
            || target::status(store, owner.target())?.revision.as_ref() != Some(&revision)
        {
            return Err(ControllerError::Mismatch);
        }
        let existing: Option<(String, Vec<u8>)> = store
            .read_connection()
            .query_row(
                "SELECT state,body FROM local_controller_runs WHERE wave=?1",
                [active.id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((state, body)) = existing {
            let record = Record::decode(&body, &[&RUN_SCHEMA])
                .map_err(|e| ControllerError::Canonical(e.to_string()))?;
            let old: RunSpec = serde_json::from_value(
                serde_json::from_slice::<serde_json::Value>(&body)?["spec"].clone(),
            )?;
            if record.canonical_bytes() != body
                || old.wave != active.id.as_str()
                || old.policy != *policy
            {
                return Err(ControllerError::Mismatch);
            }
            return Err(ControllerError::DispatchHeld(state));
        }
        let spec = RunSpec {
            target: owner.target().into(),
            revision: revision.to_string(),
            epoch: owner.authority_epoch().as_str().into(),
            wave: active.id.to_string(),
            policy: policy.clone(),
            deadline_ms,
        };
        let record = canonical(&spec)?;
        let object = archive::put_object(store, &record.canonical_bytes())?;
        let retention = target::ArtifactRetentionPermit::new(
            store,
            owner,
            &archive_guard,
            &response_guard,
            &authority_guard,
        )?;
        target::retain_artifacts_under_guards(store, &revision, &[], &[object], &retention)?;
        store.connection().execute(
            "INSERT INTO local_controller_runs(wave,id,epoch,state,body) VALUES(?1,?2,?3,'dispatching',?4)",
            params![active.id.as_str(), record.id().as_str(), spec.epoch, record.canonical_bytes()],
        )?;
        spec
    };
    let result = run(
        store,
        owner,
        broker,
        carrier,
        executor,
        permit,
        &spec,
        &active.id,
        cancel,
        destination,
    );
    let (state, detail) = match &result {
        Ok(DriveResult::Completed { completion, .. }) => {
            ("completed", serde_json::to_vec(completion)?)
        }
        Ok(DriveResult::Held { detail, .. }) => {
            ("held", serde_json::to_vec(&json!({"detail":detail}))?)
        }
        _ => (
            "unknown",
            serde_json::to_vec(&json!({"error":result.as_ref().err().map(ToString::to_string)}))?,
        ),
    };
    // The external work may finish after an operator freezes or quarantines
    // this project. Record its observation only while the exact active epoch
    // and response barrier still authorize a project-database write. A lost
    // guard leaves the durable `dispatching` row as an explicit unknown.
    let _archive = archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let _authority = target::authorize(store, owner)?;
    let revision = RecordId::parse(&spec.revision).map_err(|_| ControllerError::Mismatch)?;
    if spec.epoch != owner.authority_epoch().as_str()
        || target::status(store, owner.target())?.revision.as_ref() != Some(&revision)
        || store.connection().execute(
            "UPDATE local_controller_runs SET state=?2,observation=?3 WHERE wave=?1 AND state='dispatching' AND epoch=?4",
            params![active.id.as_str(), state, detail, spec.epoch],
        )? != 1
    {
        return Err(ControllerError::Mismatch);
    }
    result
}
