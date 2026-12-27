//! Materializing a composed candidate.

use super::*;

/// Write `entries` as a candidate commit on `baseline` and retain it, the
/// way [`compose`] does: Git objects only, the commit's snapshot checked
/// against `entries`, then retained. `blobs` holds content the archive does
/// not have yet, by SHA-256. Returns the subject, tree and commit.
pub(crate) fn materialize_candidate(
    store: &mut CollaborationStore,
    repo: &Path,
    baseline: &RetainedSnapshot,
    entries: &Entries,
    blobs: HashMap<[u8; 32], Vec<u8>>,
) -> Result<(SourceSnapshotId, String, CommitOid), ComposeError> {
    let expected = SourceSnapshot::new(
        entries
            .iter()
            .map(|(path, (kind, digest))| {
                SourceEntry::from_content_digest(path.clone(), *kind, *digest)
            })
            .collect::<Vec<_>>(),
    )
    .map_err(|error| ComposeError::Archive(ArchiveError::InvalidSnapshot(error)))?
    .id();
    let (tree, commit) = {
        let _use = crate::collaboration_gc::archive_use(store)
            .map_err(|source| io(&crate::collaboration_gc::lock_path(store), source))?;
        // Proposed content goes into the archive first, as merged content
        // does, so the reader finds it whatever its cache holds.
        for (digest, bytes) in &blobs {
            let stored = collaboration_archive::put_object(store, bytes)?;
            if stored != ObjectDigest::from_bytes(*digest) {
                return Err(ComposeError::Archive(ArchiveError::CorruptObject {
                    digest: stored.hex(),
                }));
            }
        }
        let mut reader = Reader {
            store,
            cache: HashMap::new(),
            cached_bytes: 0,
            charged: HashSet::new(),
            manifests: HashMap::new(),
            bytes: 0,
        };
        let baseline_entries = reader.entries(&baseline.snapshot_id)?;
        let scratch = tempfile::tempdir().map_err(|source| io(Path::new("<tempdir>"), source))?;
        materialize(
            &mut reader,
            repo,
            scratch.path(),
            baseline,
            &baseline_entries,
            entries,
        )?
    };
    let observed = collaboration_archive::snapshot_of_commit(repo, &commit)?.id();
    if observed != expected {
        return Err(ComposeError::SubjectMismatch {
            commit: commit.as_str().to_string(),
            expected: expected.to_string(),
            observed: observed.to_string(),
        });
    }
    let retained =
        collaboration_archive::retain_snapshot_with(store, repo, &commit, &mut |_| Ok(()))?;
    if retained.snapshot_id != expected {
        return Err(ComposeError::SubjectMismatch {
            commit: commit.as_str().to_string(),
            expected: expected.to_string(),
            observed: retained.snapshot_id.to_string(),
        });
    }
    Ok((expected, tree, commit))
}
