//! Whether the old and current state still hold.

use super::*;

pub(super) fn unchanged_old(
    store: &CollaborationStore,
    old: &mut OldWorkspace,
) -> Result<(), GenerationError> {
    if !token(&old.session)
        || !old.absolute_root.is_absolute()
        || old.pending_contributions.len() > 1024
    {
        return Err(invalid("old workspace observation"));
    }
    let canonical = old.absolute_root.canonicalize()?;
    if canonical != old.absolute_root
        || !std::fs::symlink_metadata(&canonical)?.is_dir()
        || store.project_dir().starts_with(&canonical)
    {
        return Err(invalid("old workspace aliases generation storage"));
    }
    if canonical.starts_with(store.project_dir()) && old.generation.is_none() {
        return Err(invalid("old workspace aliases generation storage"));
    }
    let mut pending = BTreeSet::new();
    for reference in &old.pending_contributions {
        let reference = id(reference)?;
        if archive::retained_contribution(store, &reference)?.is_none() {
            return Err(invalid("pending contribution is not retained"));
        }
        if !pending.insert(reference.to_string()) {
            return Err(invalid("duplicate pending contribution"));
        }
    }
    old.pending_contributions = pending.into_iter().collect();
    if let Some(previous) = &old.generation {
        let previous = inspect_prepared(store, &id(previous)?)?;
        if previous.absolute_root() != old.absolute_root {
            return Err(invalid("old generation root mapping"));
        }
    }
    Ok(())
}

pub(super) fn current(
    conn: &rusqlite::Connection,
    owner: &ControllerOwner,
    spec: &IntentSpec,
) -> Result<(), GenerationError> {
    let active: (Option<String>, String) = conn.query_row(
        "SELECT active_revision,phase FROM local_targets WHERE target=?1",
        [owner.target()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if spec.target != owner.target()
        || spec.epoch != owner.authority_epoch().as_str()
        || active != (Some(spec.revision.clone()), "verifying".into())
    {
        return Err(GenerationError::Stale);
    }
    Ok(())
}

pub(super) fn snapshot(
    store: &CollaborationStore,
    source: &str,
) -> Result<SourceSnapshot, GenerationError> {
    let source = SourceSnapshotId::parse(source).map_err(|_| invalid("source identity"))?;
    if archive::retained(store, &source)?.is_none() {
        return Err(invalid("source is not retained"));
    }
    let validated = archive::validate_snapshot_bounded(
        store,
        &source,
        crate::execution_snapshot::RECONSTRUCTION_LIMITS,
        |_| {},
    )?;
    let manifest = validated.snapshot().clone();
    if manifest.id() != source {
        return Err(invalid("source manifest digest"));
    }
    crate::execution_snapshot::portable(&manifest)?;
    Ok(manifest)
}

pub(super) fn roots(
    conn: &rusqlite::Connection,
    generation: &RecordId,
    kind: &str,
    reference: &str,
) -> Result<(), GenerationError> {
    conn.execute(
        "INSERT OR IGNORE INTO local_generation_roots(generation,kind,reference) VALUES(?1,?2,?3)",
        params![generation.as_str(), kind, reference],
    )?;
    Ok(())
}
