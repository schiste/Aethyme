//! Acquiring the controller and checking its owner.

use super::*;

/// Appoint on first use, or re-acquire the existing appointment. This entry
/// point is for a trusted local operator, never a contribution listener.
pub fn acquire_controller(
    store: &mut CollaborationStore,
    target: &str,
    issuer: &str,
) -> Result<ControllerOwner, TargetError> {
    nonempty(target, "target")?;
    nonempty(issuer, "issuer")?;
    let (epoch, _authority) = crate::local_authority::acquire(store)?;
    let locks = store.project_dir().join("controller-locks");
    std::fs::create_dir_all(&locks)?;
    crate::host_state::protect_host_state_path(&locks, true)?;
    let lock = ExclusiveFileLock::try_acquire(open_lock_file(&locks.join(format!(
        "{}.lock",
        ObjectDigest::of(target.as_bytes()).hex()
    )))?)?
    .ok_or(TargetError::ControllerBusy)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT OR IGNORE INTO local_targets (target, issuer) VALUES (?1, ?2)",
        (target, issuer),
    )?;
    let appointed: String = tx.query_row(
        "SELECT issuer FROM local_targets WHERE target = ?1",
        [target],
        |r| r.get(0),
    )?;
    if appointed != issuer {
        return Err(TargetError::Unauthorized);
    }
    tx.commit()?;
    Ok(ControllerOwner {
        project_dir: store.project_dir().into(),
        target: target.into(),
        issuer: issuer.into(),
        _lock: lock,
        epoch,
    })
}

pub(super) fn validate_owner(
    store: &CollaborationStore,
    owner: &ControllerOwner,
) -> Result<(), TargetError> {
    validate_owner_project(store, owner)?;
    validate_owner_issuer(store, owner)
}

pub(super) fn validate_owner_project(
    store: &CollaborationStore,
    owner: &ControllerOwner,
) -> Result<(), TargetError> {
    if store.project_dir() != owner.project_dir {
        return Err(TargetError::Unauthorized);
    }
    Ok(())
}

pub(super) fn validate_owner_issuer(
    store: &CollaborationStore,
    owner: &ControllerOwner,
) -> Result<(), TargetError> {
    let issuer: Option<String> = store
        .read_connection()
        .query_row(
            "SELECT issuer FROM local_targets WHERE target = ?1",
            [&owner.target],
            |r| r.get(0),
        )
        .optional()?;
    if issuer.as_deref() != Some(owner.issuer.as_str()) {
        return Err(TargetError::Unauthorized);
    }
    Ok(())
}
