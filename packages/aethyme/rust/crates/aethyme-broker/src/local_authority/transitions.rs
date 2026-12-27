//! Freezing, quarantining and resuming.

use super::*;

/// Trusted operator kill switch/announced restore entry. Closes cooperative
/// ingress and rotates the witness before any DB write. Existing effects are
/// not cancelled or rolled back; their liveness and consumption remain unknown.
pub fn freeze(
    store: &mut CollaborationStore,
    expected: &Epoch,
    reason: &str,
) -> Result<Witness, AuthorityError> {
    if reason.trim().is_empty() || reason.len() > 4096 {
        return Err(AuthorityError::Invalid("freeze reason".into()));
    }
    let path = directory(store)?;
    let _exclusive = ExclusiveFileLock::acquire(open_lock_file(&path.join("ingress.lock"))?)?;
    let current = read(&path)?;
    if current.status != Status::Active
        || &current.epoch != expected
        || bound(store.read_connection())?.as_ref() != Some(expected)
    {
        return Err(AuthorityError::Stale);
    }
    let mut next = Witness {
        version: 2,
        origin: Some(WitnessOrigin::OperatorFreeze),
        epoch: fresh_epoch()?,
        status: Status::Frozen,
        checkpoint: None,
        reason: Some(reason.into()),
    };
    write(&path, &next)?; // Any subsequent failure leaves ingress closed.
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    if bound(&tx)?.as_ref() != Some(expected) {
        return Err(AuthorityError::Stale);
    }
    tx.execute(
        "UPDATE local_authority_state SET epoch=?1 WHERE singleton=1",
        [next.epoch.as_str()],
    )?;
    quarantine(&tx)?;
    next.checkpoint = Some(checkpoint(&tx)?);
    tx.commit()?;
    write(&path, &next)?;
    Ok(next)
}

pub(super) fn quarantine(conn: &Connection) -> Result<(), AuthorityError> {
    // Freeze is not proof that the worker died, or that an external effect failed.
    conn.execute("UPDATE local_budget_reservations SET phase='consumption_unknown',detail='authority frozen; attempt liveness unknown',version=version+1 WHERE phase='completion_pending'",[])?;
    conn.execute("UPDATE local_waves SET phase='outcome_unknown',detail='authority frozen; dispatch or verification requires reconciliation' WHERE phase IN ('composing','verifying')",[])?;
    conn.execute("UPDATE local_waves SET phase='stopped',detail='authority frozen before dispatch' WHERE phase='frozen'",[])?;
    conn.execute("UPDATE local_targets SET phase=CASE WHEN EXISTS(SELECT 1 FROM local_waves w WHERE w.target=local_targets.target AND w.phase='outcome_unknown') THEN 'stop_requested' ELSE 'stopped' END,resume_phase=NULL,version=version+1",[])?;
    Ok(())
}

/// Resume only an exact reconciled checkpoint. Rewound/missing ledger history
/// stays frozen; reconstructing that history from trusted archived receipts is
/// a future adapter, not an unchecked acknowledgement flag. Rebinding rotates
/// again so old owners/attempts never become current, even for the same revision.
pub fn resume(store: &mut CollaborationStore, expected: &Epoch) -> Result<Witness, AuthorityError> {
    let path = directory(store)?;
    let _exclusive = ExclusiveFileLock::acquire(open_lock_file(&path.join("ingress.lock"))?)?;
    if crate::collaboration_sensitive::tombstone_present_for_project_dir(store.project_dir())
        .map_err(|error| AuthorityError::Invalid(error.to_string()))?
    {
        return Err(AuthorityError::Frozen);
    }
    let current = read(&path)?;
    if current.status != Status::Frozen || &current.epoch != expected {
        return Err(AuthorityError::Stale);
    }
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let saved = current.checkpoint.as_deref().ok_or(AuthorityError::Stale)?;
    if checkpoint(&tx)? != saved {
        return Err(AuthorityError::Stale);
    }
    let epoch = fresh_epoch()?;
    // Persist the new frozen token first. A crash cannot reactivate the old DB.
    let mut next = Witness {
        version: 2,
        origin: Some(WitnessOrigin::Resume),
        epoch: epoch.clone(),
        ..current
    };
    write(&path, &next)?;
    tx.execute("INSERT INTO local_authority_state(singleton,epoch) VALUES(1,?1) ON CONFLICT(singleton) DO UPDATE SET epoch=excluded.epoch",[epoch.as_str()])?;
    tx.commit()?;
    next.status = Status::Active;
    next.origin = Some(WitnessOrigin::Active);
    next.checkpoint = None;
    next.reason = None;
    write(&path, &next)?;
    Ok(next)
}

/// Crash before a freeze checkpoint was published cannot silently resume.
/// A trusted operator may complete quarantine against the exact frozen token;
/// it is forbidden after a checkpoint exists (which could be an announced restore).
pub fn complete_interrupted_freeze(
    store: &mut CollaborationStore,
    expected: &Epoch,
) -> Result<Witness, AuthorityError> {
    let path = directory(store)?;
    let _exclusive = ExclusiveFileLock::acquire(open_lock_file(&path.join("ingress.lock"))?)?;
    let mut current = read(&path)?;
    if current.status != Status::Frozen
        || &current.epoch != expected
        || current.checkpoint.is_some()
    {
        return Err(AuthorityError::Stale);
    }
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current_binding = bound(&tx)?;
    if current.origin == Some(WitnessOrigin::InitialInstallation)
        && current.reason.as_deref() == Some(INITIAL_INSTALLATION_INTERRUPTED)
    {
        // This exact witness is persisted before the first Active state can be
        // published, so historical Local records may predate authority. The
        // typed origin prevents an operator-selected reason from claiming this
        // recovery path.
        match current_binding {
            Some(bound_epoch) if bound_epoch == current.epoch => {}
            Some(_) => return Err(AuthorityError::Stale),
            None => {
                tx.execute(
                    "INSERT INTO local_authority_state(singleton,epoch) VALUES(1,?1)",
                    [current.epoch.as_str()],
                )?;
            }
        }
    } else {
        if current_binding.is_none() {
            return Err(AuthorityError::Stale);
        }
        tx.execute(
            "UPDATE local_authority_state SET epoch=?1 WHERE singleton=1",
            [current.epoch.as_str()],
        )?;
    }
    quarantine(&tx)?;
    current.checkpoint = Some(checkpoint(&tx)?);
    tx.commit()?;
    write(&path, &current)?;
    Ok(current)
}
