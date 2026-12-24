//! Retaining artifacts under guards.

use super::*;

/// Attach exact candidate snapshots and record objects to this revision.
/// Callers supply every referenced snapshot; an object root alone is not a
/// promise to retain source named inside an arbitrary record.
pub fn retain_artifacts(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    id: &RecordId,
    snapshots: &[SourceSnapshotId],
    objects: &[ObjectDigest],
) -> Result<(), TargetError> {
    // Retention touches both archive objects and revision content. Keep the
    // shared guards in the documented archive -> response -> authority order.
    let archive_guard = archive_use(store)?;
    let response_guard = crate::collaboration_sensitive::response_use(store)?;
    let authority_guard = authorize(store, owner)?;
    let permit = ArtifactRetentionPermit::new(
        store,
        owner,
        &archive_guard,
        &response_guard,
        &authority_guard,
    )?;
    retain_artifacts_under_guards(store, id, snapshots, objects, &permit)
}

/// Check that an artifact's record, manifest, and file objects are still
/// retained by its unreleased target revision. The caller holds the archive
/// guard through this check and reconstruction so GC cannot remove an object
/// between the two steps.
pub(crate) fn artifact_objects_are_retained(
    store: &CollaborationStore,
    revision: &RecordId,
    objects: &[ObjectDigest],
    archive: &crate::collaboration_gc::ArchiveUse,
) -> Result<bool, TargetError> {
    if !archive.covers(store) {
        return Err(TargetError::Unauthorized);
    }
    let released: Option<bool> = store
        .read_connection()
        .query_row(
            "SELECT released FROM local_target_revisions WHERE revision = ?1",
            [revision.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    match released {
        None | Some(true) => return Ok(false),
        Some(false) => {}
    }
    for object in objects {
        let rooted: bool = store.read_connection().query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM local_target_roots
                 WHERE revision = ?1 AND kind = 'object' AND reference = ?2
             )",
            rusqlite::params![revision.as_str(), object.hex()],
            |row| row.get(0),
        )?;
        if !rooted {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) struct ArtifactRetentionPermit<'a> {
    pub(super) owner: &'a ControllerOwner,
    pub(super) _archive: &'a crate::collaboration_gc::ArchiveUse,
    pub(super) response: &'a crate::collaboration_sensitive::ResponseUse,
    pub(super) _authority: &'a crate::local_authority::Guard,
}

impl<'a> ArtifactRetentionPermit<'a> {
    pub(crate) fn new(
        store: &CollaborationStore,
        owner: &'a ControllerOwner,
        archive: &'a crate::collaboration_gc::ArchiveUse,
        response: &'a crate::collaboration_sensitive::ResponseUse,
        authority: &'a crate::local_authority::Guard,
    ) -> Result<Self, TargetError> {
        if !archive.covers(store)
            || !response.covers(store)
            || !authority.covers_active(store, &owner.epoch)
        {
            return Err(TargetError::Unauthorized);
        }
        crate::collaboration_sensitive::ensure_available(store)?;
        validate_owner(store, owner)?;
        Ok(Self {
            owner,
            _archive: archive,
            response,
            _authority: authority,
        })
    }
}

/// Attach artifacts when the caller already owns all three shared guards in
/// archive -> response -> authority order. The guard arguments make the lock
/// lifetime explicit and avoid recursively opening the archive flock.
pub(crate) fn retain_artifacts_under_guards(
    store: &mut CollaborationStore,
    id: &RecordId,
    snapshots: &[SourceSnapshotId],
    objects: &[ObjectDigest],
    permit: &ArtifactRetentionPermit<'_>,
) -> Result<(), TargetError> {
    let revision = load_revision_under_response(store, id, permit.response)?;
    if revision.target != permit.owner.target || revision.issuer != permit.owner.issuer {
        return Err(TargetError::Unauthorized);
    }
    for snapshot in snapshots {
        require_snapshot(store, snapshot.as_str())?;
    }
    for object in objects {
        archive::read_object(store, object)?;
    }
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let released: bool = tx.query_row(
        "SELECT released FROM local_target_revisions WHERE revision = ?1",
        [id.as_str()],
        |r| r.get(0),
    )?;
    if released {
        return Err(TargetError::Released);
    }
    for snapshot in snapshots {
        tx.execute(
            "INSERT OR IGNORE INTO local_target_roots VALUES (?1, 'snapshot', ?2)",
            (id.as_str(), snapshot.as_str()),
        )?;
    }
    for object in objects {
        tx.execute(
            "INSERT OR IGNORE INTO local_target_roots VALUES (?1, 'object', ?2)",
            (id.as_str(), object.hex()),
        )?;
    }
    tx.commit()?;
    Ok(())
}
