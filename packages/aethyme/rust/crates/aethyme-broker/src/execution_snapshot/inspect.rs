//! Reading descriptors and inspecting a completion.

use super::*;

pub(super) fn require_completion_root(
    store: &CollaborationStore,
    completion: &RecordId,
    kind: &str,
    reference: &str,
) -> Result<(), SnapshotError> {
    let rooted: bool = store
        .read_connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM local_controller_completion_roots
             WHERE completion=?1 AND kind=?2 AND reference=?3)",
            rusqlite::params![completion.as_str(), kind, reference],
            |row| row.get(0),
        )
        .map_err(target::TargetError::from)?;
    if !rooted {
        return Err(SnapshotError::Invalid(format!(
            "execution {kind} is not retained by completion"
        )));
    }
    Ok(())
}

pub(super) fn read_descriptor_object(
    store: &CollaborationStore,
    digest: &ObjectDigest,
    max_bytes: usize,
) -> Result<Vec<u8>, SnapshotError> {
    match archive::read_object_bounded(store, digest, max_bytes) {
        Err(archive::ArchiveError::ObjectTooLarge { .. }) => Err(SnapshotError::Limit),
        result => result.map_err(Into::into),
    }
}

pub(super) fn inspect(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
    total: &mut u64,
) -> Result<SourceSnapshot, SnapshotError> {
    let retained = archive::retained(store, id)?
        .ok_or_else(|| SnapshotError::Invalid("required source is unavailable".into()))?;
    if retained.content_bytes > MAX_INPUT_BYTES || retained.entry_count > MAX_FILES as u64 {
        return Err(SnapshotError::Limit);
    }
    let remaining = MAX_INPUT_BYTES
        .checked_sub(*total)
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or(SnapshotError::Limit)?;
    let mut unresolved_pointer = false;
    let validated = archive::validate_snapshot_bounded(
        store,
        id,
        RECONSTRUCTION_LIMITS.with_max_output_bytes(remaining),
        |contents| unresolved_pointer |= unresolved_lfs(contents),
    )?;
    if unresolved_pointer {
        return Err(SnapshotError::Unsupported("unresolved LFS pointer".into()));
    }
    let snapshot = validated.snapshot().clone();
    portable(&snapshot)?;
    *total = total
        .checked_add(validated.output_bytes())
        .ok_or(SnapshotError::Limit)?;
    if *total > MAX_INPUT_BYTES {
        return Err(SnapshotError::Limit);
    }
    Ok(snapshot)
}

pub(crate) fn portable(snapshot: &SourceSnapshot) -> Result<(), SnapshotError> {
    // This is the common boundary for execution inputs, local generations,
    // and parsed artifacts. Bound logical nodes and path sizes before building
    // prefix keys; `inspect_roles` separately enforces the all-role total.
    validate_materialization_bounds(&[("source", snapshot)])?;
    // Keep one owned folded key per distinct materialized node. Repeated long
    // directory prefixes are looked up by borrowing `folded`; cloning every
    // prefix for every file would multiply memory by file count × depth.
    let mut prefixes: BTreeMap<String, (&str, bool)> = BTreeMap::new();
    for entry in snapshot.entries() {
        let path = std::str::from_utf8(entry.path())
            .map_err(|_| SnapshotError::Unsupported("non-UTF-8 path".into()))?;
        if entry.kind() == EntryKind::Symlink || path.contains('\\') {
            return Err(SnapshotError::Unsupported(
                "symlink or nonportable path".into(),
            ));
        }
        // Refuse both exact filesystem collisions and folded directory aliases.
        let components: Vec<_> = path.split('/').collect();
        let mut folded = String::new();
        let mut original_end = 0;
        for (index, component) in components.iter().enumerate() {
            if index > 0 {
                folded.push('/');
                original_end += 1;
            }
            folded.extend(component.nfc().flat_map(char::to_lowercase));
            original_end += component.len();
            let original = &path[..original_end];
            let is_file = index + 1 == components.len();
            if let Some((old_original, old_is_file)) = prefixes.get(folded.as_str()) {
                if *old_original != original || *old_is_file || is_file {
                    return Err(SnapshotError::Unsupported("folded path collision".into()));
                }
            } else {
                prefixes.insert(folded.clone(), (original, is_file));
            }
        }
    }
    Ok(())
}
