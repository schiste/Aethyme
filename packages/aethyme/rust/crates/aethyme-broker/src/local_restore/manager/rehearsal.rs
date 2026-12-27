//! Rehearsing a restore.

use super::*;

/// A source-only private materialization. It never runs archived commands or
/// grants acceptance. Callers choose any subsequent trusted check separately.
pub fn rehearse(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    import_id: &RecordId,
    source: &SourceSnapshotId,
    operation: &str,
) -> Result<PathBuf, RestoreError> {
    rehearse_with(store, owner, import_id, source, operation, &mut |_| Ok(()))
}

pub(in super::super) fn rehearse_with(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    import_id: &RecordId,
    source: &SourceSnapshotId,
    operation: &str,
    after_materialize: &mut dyn FnMut(&Path) -> Result<(), RestoreError>,
) -> Result<PathBuf, RestoreError> {
    if !token(operation) {
        return Err(invalid("rehearsal operation"));
    }
    let _guard = target::authorize(store, owner)?;
    let _archive = gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let (_, bundle) = load(store, import_id)?;
    if !bundle.header.sources.contains(&source.to_string()) {
        return Err(RestoreError::Missing(source.to_string()));
    }
    let manifest =
        archive::parse_manifest(&bundle.objects[&ObjectDigest::of_snapshot(source).hex()])
            .ok_or_else(|| invalid("source manifest"))?;
    if manifest
        .entries()
        .iter()
        .any(|e| e.kind() == aethyme_contracts::experimental_v0::EntryKind::Symlink)
    {
        return Err(RestoreError::Unsupported(
            "symlink rehearsal (historical export preserves the raw link)".into(),
        ));
    }
    let epoch = owner.authority_epoch().as_str().to_string();
    let intent = canonical(
        &serde_json::json!({"profile":PROFILE,"import":import_id.as_str(),"source":source.as_str(),"target":owner.target(),"epoch":epoch,"operation":operation}),
    )?;
    let id = ObjectDigest::of(&intent).hex();
    let parent = store.project_dir().join("import-rehearsals");
    crate::local_generation::private_directory(&parent)?;
    let directory = parent.join(&id);
    let root = directory.join("source");
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<(Vec<u8>, String)> = tx
        .query_row(
            "SELECT body,state FROM local_import_rehearsals WHERE id=?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((body, state)) = existing {
        if body != intent {
            return Err(invalid("rehearsal identity"));
        }
        tx.commit()?;
        if state != "prepared" {
            return Err(RestoreError::Unknown);
        }
        crate::local_generation::check_private_directory(&parent)?;
        crate::local_generation::check_private_directory(&directory)?;
        if std::fs::read(directory.join("PREPARED"))? != intent {
            return Err(invalid("rehearsal seal"));
        }
        verify_tree(&root, &manifest)?;
        return Ok(root);
    }
    let count: i64 = tx.query_row("SELECT count(*) FROM local_import_rehearsals", [], |r| {
        r.get(0)
    })?;
    if count >= 4096 {
        return Err(invalid("rehearsal capacity"));
    }
    tx.execute(
        "INSERT INTO local_import_rehearsals(id,import_id,body,state) VALUES(?1,?2,?3,'intent')",
        params![id, import_id.as_str(), intent],
    )?;
    tx.commit()?;
    std::fs::create_dir(&directory)?;
    crate::host_state::protect_host_state_path(&directory, true)?;
    crate::local_generation::check_private_directory(&directory)?;
    archive::reconstruct_manifest(store, source, &root)?;
    crate::host_state::protect_host_state_path(&root, true)?;
    after_materialize(&root)?;
    crate::local_generation::check_private_directory(&parent)?;
    crate::local_generation::check_private_directory(&directory)?;
    verify_tree(&root, &manifest)?;
    crate::local_generation::sync_tree(&root)?;
    crate::local_generation::write_sync(&directory.join("PREPARED"), &intent)?;
    crate::collaboration_state::sync_directory(&directory)?;
    crate::collaboration_state::sync_directory(&parent)?;
    let _current = target::authorize(store, owner)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE local_import_rehearsals SET state='prepared' WHERE id=?1 AND state='intent'",
        [&id],
    )?;
    tx.commit()?;
    Ok(root)
}
