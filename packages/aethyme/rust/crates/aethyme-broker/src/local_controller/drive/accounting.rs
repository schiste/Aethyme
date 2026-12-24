//! Validating the policy and reserving and closing budget.

use super::*;

impl DrivePolicy {
    pub(in super::super) fn validate(&self) -> Result<(), ControllerError> {
        if !(1..=900_000).contains(&self.max_wall_ms)
            || self.execution.profile.build_limits.timeout_ms > 60_000
            || self.execution.profile.verifier_limits.timeout_ms > 60_000
            || self.execution.preparation.is_some()
        {
            return Err(ControllerError::Mismatch);
        }
        Ok(())
    }
}

pub(super) fn canonical(spec: &RunSpec) -> Result<Record, ControllerError> {
    Record::decode(
        &serde_json::to_vec(&json!({"schema":RUN_SCHEMA.name,"spec":spec}))?,
        &[&RUN_SCHEMA],
    )
    .map_err(|error| ControllerError::Canonical(error.to_string()))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn reserve(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    wave: &RecordId,
    recipe: &RecordId,
    label: &str,
    units: budget::Units,
    kind: WorkKind,
    deadline: i64,
) -> Result<budget::Attempt, ControllerError> {
    let nonce = ObjectDigest::of(
        format!(
            "controller:{wave}:{recipe}:{label}:{}",
            owner.authority_epoch().as_str()
        )
        .as_bytes(),
    );
    budget::admit(
        store,
        owner,
        wave,
        budget::Request {
            nonce: format!("sha256:{}", nonce.hex()),
            recipe: recipe.to_string(),
            kind,
            units,
            max_attempts: 1,
            deadline_ms: deadline,
        },
        AdmissionRoute::Direct,
        clock,
    )
}

pub(super) fn close(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    attempt: &budget::Attempt,
) -> Result<(), ControllerError> {
    let r = budget::load(store, attempt.reservation())?;
    budget::close(store, owner, &r.id, r.version)?;
    Ok(())
}
