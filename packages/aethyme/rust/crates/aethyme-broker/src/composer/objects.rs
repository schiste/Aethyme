//! Reading and retaining Git objects.

use super::*;

/// The entries of retained snapshot `id`, verified against its digest.
pub(crate) fn snapshot_entries(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
) -> Result<Entries, ComposeError> {
    let mut reader = Reader {
        store,
        cache: HashMap::new(),
        cached_bytes: 0,
        charged: HashSet::new(),
        manifests: HashMap::new(),
        bytes: 0,
    };
    reader.entries(id)
}

/// The bytes of one retained blob, verified against its digest.
pub(crate) fn blob(store: &CollaborationStore, digest: &[u8; 32]) -> Result<Vec<u8>, ComposeError> {
    let mut reader = Reader {
        store,
        cache: HashMap::new(),
        cached_bytes: 0,
        charged: HashSet::new(),
        manifests: HashMap::new(),
        bytes: 0,
    };
    reader.blob(digest)
}

/// The retained snapshot of `commit`, read from Git as capture reads it.
pub(crate) fn retain_commit(
    store: &mut CollaborationStore,
    repo: &Path,
    commit: &CommitOid,
) -> Result<RetainedSnapshot, ComposeError> {
    let retained =
        collaboration_archive::retain_snapshot_with(store, repo, commit, &mut |_| Ok(()))?;
    Ok(RetainedSnapshot {
        commit: commit.clone(),
        ..retained
    })
}

/// Whether `ancestor` is `descendant` or one of its ancestors.
pub(super) fn is_ancestor(
    repo: &Path,
    ancestor: &CommitOid,
    descendant: &CommitOid,
) -> Result<bool, ComposeError> {
    let output = collaboration_archive::git(repo)
        .args([
            "merge-base",
            "--is-ancestor",
            ancestor.as_str(),
            descendant.as_str(),
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|source| io(Path::new("git"), source))?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(ComposeError::Git(format!(
            "merge-base --is-ancestor: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
}
