//! The raw files of a commit.

use super::*;

/// Read the tree named by the verified raw commit object. Replacement refs,
/// grafts and caller object-directory overrides cannot change this binding.
pub(crate) fn raw_commit_tree(repo: &Path, commit: &CommitOid) -> Result<String, ArchiveError> {
    refuse_partial_clone(repo)?;
    let mut reader = ObjectReader::open(repo)?;
    let (kind, body) = reader.read_whole(commit.as_str())?;
    if kind != "commit" {
        return Err(ArchiveError::NotACommit {
            oid: commit.as_str().to_string(),
        });
    }
    commit_tree(commit.as_str(), &body, reader.format)
}

/// The #652 snapshot of `commit`'s committed bytes, read from the repository
/// and retained nowhere. It names a candidate before anything decides to keep
/// it (#663). It makes every refusal [`retain_snapshot_with`] makes, so it
/// names a snapshot exactly when retaining the same commit would succeed
/// with the same ID (barring a source that disappears in between). It reads
/// and hashes every blob: O(bytes of the tree) per call, with no cache.
/// Read a bounded ordinary policy blob from verified raw Git objects. No
/// replacement refs, grafts, alternate object paths, or lazy fetch can alter it.
pub(crate) fn raw_file_at_commit(
    repo: &Path,
    commit: &CommitOid,
    path: &[u8],
) -> Result<Option<Vec<u8>>, ArchiveError> {
    refuse_partial_clone(repo)?;
    let mut reader = ObjectReader::open(repo)?;
    let entries = commit_entries(repo, &mut reader, commit)?;
    let Some(entry) = entries.iter().find(|e| e.path == path) else {
        return Ok(None);
    };
    if entry.mode != "100644" && entry.mode != "100755" {
        return Err(ArchiveError::UnsupportedEntry {
            path: path.to_vec(),
            mode: entry.mode.clone(),
        });
    }
    let (kind, bytes) = reader.read_whole(&entry.oid)?;
    if kind != "blob" || bytes.len() > 1024 * 1024 {
        return Err(ArchiveError::SourceMismatch {
            oid: entry.oid.clone(),
        });
    }
    Ok(Some(bytes))
}

pub fn snapshot_of_commit(repo: &Path, commit: &CommitOid) -> Result<SourceSnapshot, ArchiveError> {
    refuse_partial_clone(repo)?;
    let mut reader = ObjectReader::open(repo)?;
    let tree = commit_entries(repo, &mut reader, commit)?;
    let mut entries = Vec::with_capacity(tree.len());
    for entry in &tree {
        let Some((kind, size)) = reader.request(&entry.oid)? else {
            return Err(ArchiveError::SourceUnavailable {
                oid: entry.oid.clone(),
                detail: format!(
                    "blob for {} is missing from the repository",
                    String::from_utf8_lossy(&entry.path)
                ),
            });
        };
        if kind != "blob" {
            return Err(ArchiveError::SourceMismatch {
                oid: entry.oid.clone(),
            });
        }
        let content = reader.copy_body(&entry.oid, &kind, size, &mut std::io::sink())?;
        entries.push(SourceEntry::from_content_digest(
            entry.path.clone(),
            EntryKind::from_git_mode(&entry.mode).expect("checked by commit_entries"),
            content,
        ));
    }
    Ok(SourceSnapshot::new(entries)?)
}
