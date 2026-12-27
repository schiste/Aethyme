//! Acquiring the authority guards.

use super::*;

/// Initialize only an unbound store with no witness. An interrupted initial
/// installation stays frozen and needs explicit trusted-operator recovery.
pub(crate) fn acquire(store: &mut CollaborationStore) -> Result<(Epoch, Guard), AuthorityError> {
    let path = directory(store)?;
    prepare(&path)?;
    let exclusive = ExclusiveFileLock::acquire(open_lock_file(&path.join("ingress.lock"))?)?;
    if !path.join("witness.json").exists() {
        if bound(store.read_connection())?.is_some() {
            return Err(AuthorityError::Invalid("lost witness".into()));
        }
        let epoch = fresh_epoch()?;
        let frozen = Witness {
            version: 2,
            origin: Some(WitnessOrigin::InitialInstallation),
            epoch: epoch.clone(),
            status: Status::Frozen,
            checkpoint: None,
            reason: Some(INITIAL_INSTALLATION_INTERRUPTED.into()),
        };
        write(&path, &frozen)?;
        let tx = store
            .connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO local_authority_state(singleton,epoch) VALUES(1,?1)",
            [epoch.as_str()],
        )?;
        tx.commit()?;
        write(
            &path,
            &Witness {
                status: Status::Active,
                origin: Some(WitnessOrigin::Active),
                checkpoint: None,
                reason: None,
                ..frozen
            },
        )?;
    }
    let w = read(&path)?;
    matching(store.read_connection(), &w, &w.epoch)?;
    let epoch = w.epoch;
    drop(exclusive);
    let guard = guard(store, &epoch)?;
    Ok((epoch, guard))
}

pub(crate) fn guard(store: &CollaborationStore, epoch: &Epoch) -> Result<Guard, AuthorityError> {
    let path = directory(store)?;
    let file = open_lock_file(&path.join("ingress.lock"))?;
    file.lock_shared()?;
    let w = read(&path)?;
    matching(store.read_connection(), &w, epoch)?;
    Ok(Guard {
        project_dir: store.project_dir().into(),
        epoch: Some(epoch.clone()),
        active: true,
        _file: file,
    })
}

/// Guard a sensitive-response operation while authority is deliberately
/// frozen. The ingress lock serializes this check with resume; the database
/// epoch must still match the exact frozen witness.
pub(crate) fn frozen_guard(
    store: &CollaborationStore,
    epoch: &Epoch,
) -> Result<Guard, AuthorityError> {
    let path = directory(store)?;
    let file = open_lock_file(&path.join("ingress.lock"))?;
    file.lock_shared()?;
    let witness = read(&path)?;
    if witness.status != Status::Frozen {
        return Err(AuthorityError::Frozen);
    }
    if witness.checkpoint.is_none()
        || &witness.epoch != epoch
        || bound(store.read_connection())?.as_ref() != Some(epoch)
    {
        return Err(AuthorityError::Stale);
    }
    Ok(Guard {
        project_dir: store.project_dir().into(),
        epoch: Some(epoch.clone()),
        active: false,
        _file: file,
    })
}

/// GC must not reclaim from restored roots while authority is frozen or stale.
/// Archives without an initialized controller retain their existing GC behavior.
pub(crate) fn archive_guard(store: &CollaborationStore) -> Result<Guard, AuthorityError> {
    let path = directory(store)?;
    prepare(&path)?;
    let file = open_lock_file(&path.join("ingress.lock"))?;
    file.lock_shared()?;
    if !path.join("witness.json").exists() {
        if bound(store.read_connection())?.is_some() {
            return Err(AuthorityError::Invalid("lost witness".into()));
        }
        // First installation must wait for already admitted reclamation.
        return Ok(Guard {
            project_dir: store.project_dir().into(),
            epoch: None,
            active: false,
            _file: file,
        });
    }
    let w = read(&path)?;
    matching(store.read_connection(), &w, &w.epoch)?;
    Ok(Guard {
        project_dir: store.project_dir().into(),
        epoch: Some(w.epoch),
        active: true,
        _file: file,
    })
}
