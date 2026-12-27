//! Reconstructing a snapshot.

use super::*;

/// Write snapshot `id` into `dest` from the archive alone, verifying every
/// object before anything is written. `dest` must be absent or empty.
/// Returns the snapshot, whose ID equals `id`.
pub fn reconstruct(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
    dest: &Path,
) -> Result<SourceSnapshot, ArchiveError> {
    // Reclamation cannot remove anything while this read holds the archive.
    let _use = crate::collaboration_gc::archive_use(store).map_err(|source| ArchiveError::Io {
        path: crate::collaboration_gc::lock_path(store),
        source,
    })?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    // Only a snapshot this archive retained: any object whose bytes happen
    // to parse as a manifest (a committed file, say) is not one.
    if retained(store, id)?.is_none() {
        return Err(ArchiveError::NotRetained { id: id.to_string() });
    }
    reconstruct_manifest(store, id, dest)
}

/// Internal raw manifest materialization. The caller must establish retention
/// authority (a retained snapshot or a sealed artifact's exact target root).
pub(crate) fn reconstruct_manifest(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
    dest: &Path,
) -> Result<SourceSnapshot, ArchiveError> {
    let _use = crate::collaboration_gc::archive_use(store).map_err(|source| ArchiveError::Io {
        path: crate::collaboration_gc::lock_path(store),
        source,
    })?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let manifest = read_object(store, &ObjectDigest::of_snapshot(id))?;
    let corrupt = || ArchiveError::CorruptObject {
        digest: ObjectDigest::of_snapshot(id).hex(),
    };
    let snapshot = parse_manifest(&manifest).ok_or_else(corrupt)?;
    // Parsing sorts entries; only the canonical encoding is this snapshot.
    if snapshot.manifest_bytes() != manifest {
        return Err(corrupt());
    }
    // Every object first, so a damaged archive writes nothing.
    for entry in snapshot.entries() {
        let digest = ObjectDigest(*entry.content_sha256());
        if hash_file(&object_path(store, &digest)).map_err(|error| match error {
            ArchiveError::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound => {
                ArchiveError::MissingObject {
                    digest: digest.hex(),
                }
            }
            other => other,
        })? != digest
        {
            return Err(ArchiveError::CorruptObject {
                digest: digest.hex(),
            });
        }
    }
    prepare_empty_destination(dest)?;
    materialize(store, &snapshot, dest)?;
    Ok(snapshot)
}

pub(super) fn prepare_empty_destination(dest: &Path) -> Result<(), ArchiveError> {
    if std::fs::symlink_metadata(dest).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(ArchiveError::DestinationIsSymlink {
            path: dest.to_path_buf(),
        });
    }
    match std::fs::read_dir(dest) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(ArchiveError::DestinationNotEmpty {
                    path: dest.to_path_buf(),
                });
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(dest).map_err(|source| io(dest, source))?;
        }
        Err(source) => return Err(io(dest, source)),
    }
    Ok(())
}

/// Bounded counterpart to reconstruct. The complete manifest and every file
/// body are checked before the destination is created. A later archive read or
/// filesystem write failure may leave a partial destination; callers must treat
/// it as incomplete and must not use or merge it.
pub(crate) fn reconstruct_bounded(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
    dest: &Path,
    limits: ReconstructionLimits,
) -> Result<SourceSnapshot, ArchiveError> {
    let _use = crate::collaboration_gc::archive_use(store).map_err(|source| ArchiveError::Io {
        path: crate::collaboration_gc::lock_path(store),
        source,
    })?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let validated = validate_snapshot_bounded_inner(store, id, limits, &mut |_, _| Ok(()))?;
    prepare_empty_destination(dest)?;
    materialize_bounded(store, &validated.snapshot, dest, limits)?;
    Ok(validated.snapshot)
}
