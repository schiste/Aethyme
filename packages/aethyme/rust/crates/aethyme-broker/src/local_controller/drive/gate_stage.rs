//! The native gate stage of a run.

use super::*;

pub(super) fn dispatch_succeeded(outcome: crate::OperationStatus) -> bool {
    // A later availability observation cannot settle an unknown managed write.
    // Reconciled history is not the outcome of this fresh dispatch either.
    outcome == crate::OperationStatus::Succeeded
}

pub(super) fn require_fresh_native(job: &native_gates::Job) -> Result<(), ControllerError> {
    if job.state != "prepared" {
        return Err(ControllerError::DispatchHeld(format!(
            "native job {}",
            job.state
        )));
    }
    Ok(())
}

/// What the native-gate stage did for one dispatch.
pub(in super::super) enum NativeStage {
    /// `off`: the job was frozen for the record and abandoned before dispatch.
    /// No native command ran.
    Skipped(native_gates::Job),
    /// `required`: native commands ran with host authority. The completed
    /// job carries the same frozen spec as the prepared one.
    Ran(native_gates::Job),
}

/// Freeze the native job, then either abandon it before dispatch (`off`) or
/// run it once (`required`). A released prepared job can never be dispatched,
/// so `off` guarantees no candidate code runs on the host in this stage.
pub(in super::super) fn native_stage(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    policy: &DrivePolicy,
    wave_id: &RecordId,
) -> Result<NativeStage, ControllerError> {
    let prepared = native_gates::prepare(store, owner, broker, wave_id)?;
    require_fresh_native(&prepared)?;
    match policy.native_gates {
        NativeGateMode::Off => {
            let release = native_gates::release_roots(store, owner, &prepared.id)?;
            if release.status != native_gates::RootReleaseStatus::Released {
                return Err(ControllerError::Mismatch);
            }
            Ok(NativeStage::Skipped(prepared))
        }
        NativeGateMode::Required => {
            // Graph regeneration does not have this profile's process deadline.
            // Refuse that optional configuration before dispatching the job.
            if prepared.spec.graph_config_sha256.is_some() {
                return Err(ControllerError::Mismatch);
            }
            Ok(NativeStage::Ran(native_gates::run_fresh(
                store,
                owner,
                broker,
                &prepared.id,
            )?))
        }
    }
}
