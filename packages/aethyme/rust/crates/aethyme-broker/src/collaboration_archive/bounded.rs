//! Bounded reconstruction of snapshots and artifacts.

use super::*;

/// Reconstruct a retained source snapshot and bind it to the Git source
/// identity recorded at capture. The tree digest is computed while validated
/// archive blobs are already being read, using Git's blob ids and `ls-tree`
/// record framing rather than conflating the SourceSnapshotId preimage with
/// the repository tree digest.
pub(crate) fn reconstruct_bounded_with_source_identity(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
    dest: &Path,
    limits: ReconstructionLimits,
) -> Result<(SourceSnapshot, VerifiedSnapshotSourceIdentity), ArchiveError> {
    let _use = crate::collaboration_gc::archive_use(store).map_err(|source| ArchiveError::Io {
        path: crate::collaboration_gc::lock_path(store),
        source,
    })?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let binding = retained_snapshot_binding(store, id)?
        .ok_or_else(|| ArchiveError::NotRetained { id: id.to_string() })?;
    let mut tree = Sha256::new();
    let validated = {
        let mut append_tree_record = |entry: &SourceEntry, content: &[u8]| {
            if entry.path().starts_with(b".aethyme/graph/") {
                return Ok(());
            }
            let mut blob = GitHasher::new(binding.format, "blob", content.len() as u64);
            blob.update(content);
            tree.update(entry.kind().git_mode().as_bytes());
            tree.update(b" blob ");
            tree.update(blob.hex().as_bytes());
            tree.update(b"\t");
            tree.update(entry.path());
            tree.update([0]);
            Ok(())
        };
        validate_snapshot_bounded_inner(store, id, limits, &mut append_tree_record)?
    };
    if validated.snapshot.id() != *id
        || validated.snapshot.entries().len() as u64 != binding.entry_count
        || validated.output_bytes != binding.content_bytes
    {
        return Err(ArchiveError::CorruptObject {
            digest: ObjectDigest::of_snapshot(id).hex(),
        });
    }
    let source_tree_sha256 = hex(&tree.finalize());

    prepare_empty_destination(dest)?;
    materialize_bounded(store, &validated.snapshot, dest, limits)?;
    Ok((
        validated.snapshot,
        VerifiedSnapshotSourceIdentity {
            revision: binding.revision.as_str().to_owned(),
            source_tree_sha256,
        },
    ))
}

/// Reconstruct a build output manifest whose exact object references are
/// rooted by the caller's target revision. Unlike source snapshots, artifact
/// manifests are retained as target-rooted objects and have no
/// `retained_snapshots` index row. The caller must verify those roots while
/// holding `archive_use`.
pub(crate) fn reconstruct_artifact_bounded_under_guard(
    store: &CollaborationStore,
    expected: &SourceSnapshot,
    dest: &Path,
    limits: ReconstructionLimits,
    archive_use: &crate::collaboration_gc::ArchiveUse,
) -> Result<SourceSnapshot, ArchiveError> {
    let path = crate::collaboration_gc::lock_path(store);
    if !archive_use.covers(store) {
        return Err(ArchiveError::Io {
            path,
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "archive-use guard belongs to a different collaboration store",
            ),
        });
    }
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let id = expected.id();
    let validated =
        validate_manifest_bounded_inner(store, &id, Some(expected), None, limits, &mut |_, _| {
            Ok(())
        })?;
    prepare_empty_destination(dest)?;
    materialize_bounded(store, &validated.snapshot, dest, limits)?;
    Ok(validated.snapshot)
}
