//! The source-tree and fragment-set digests a manifest binds.

use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha256};

use super::mode::file_mode;
use super::{GRAPH_MANIFEST_RELPATH, GraphManifestError};

/// Digest exact tracked inputs without reading or parsing source contents.
///
/// `git ls-tree` records bind path, mode, object kind, and content object ID.
/// Graph outputs are excluded so committing a regenerated manifest does not
/// invalidate itself.
pub fn committed_source_tree_digest(
    repo_root: &Path,
    revision: &str,
) -> Result<String, GraphManifestError> {
    let output = Command::new("git")
        .args(["ls-tree", "-r", "-z", revision])
        .current_dir(repo_root)
        .output()
        .map_err(|source| GraphManifestError::Io {
            path: repo_root.to_path_buf(),
            source,
        })?;
    if !output.status.success() {
        return Err(GraphManifestError::Git(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    let mut hasher = Sha256::new();
    for record in output.stdout.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let separator = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or(GraphManifestError::InvalidGitTree)?;
        let path = &record[separator + 1..];
        if path.starts_with(b".aethyme/graph/") {
            continue;
        }
        hasher.update(record);
        hasher.update([0]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn graph_fragment_set_digest<'a>(
    files: impl IntoIterator<Item = (&'a str, &'a str, &'a [u8])>,
) -> String {
    let mut entries = files
        .into_iter()
        .filter(|(path, _, _)| *path != GRAPH_MANIFEST_RELPATH)
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| left.0.cmp(right.0));
    let mut hasher = Sha256::new();
    for (path, mode, bytes) in entries {
        hasher.update(path.as_bytes());
        hasher.update([0]);
        hasher.update(mode.as_bytes());
        hasher.update([0]);
        hasher.update(Sha256::digest(bytes));
        hasher.update([0]);
    }
    format!("{:x}", hasher.finalize())
}

pub(super) fn filesystem_fragment_set_digest(
    repo_root: &Path,
) -> Result<String, GraphManifestError> {
    let graph_root = repo_root.join(".aethyme/graph");
    let mut pending = vec![graph_root];
    let mut files = Vec::new();
    while let Some(directory) = pending.pop() {
        let entries = std::fs::read_dir(&directory).map_err(|source| GraphManifestError::Io {
            path: directory.clone(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| GraphManifestError::Io {
                path: directory.clone(),
                source,
            })?;
            let path = entry.path();
            let metadata =
                std::fs::symlink_metadata(&path).map_err(|source| GraphManifestError::Io {
                    path: path.clone(),
                    source,
                })?;
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                let relative = path
                    .strip_prefix(repo_root)
                    .map_err(|_| GraphManifestError::OutsideRepository(path.clone()))?
                    .to_str()
                    .ok_or_else(|| GraphManifestError::NonUtf8Path(path.clone()))?
                    .replace('\\', "/");
                if relative == GRAPH_MANIFEST_RELPATH {
                    continue;
                }
                let bytes = std::fs::read(&path).map_err(|source| GraphManifestError::Io {
                    path: path.clone(),
                    source,
                })?;
                files.push((relative, file_mode(&metadata), bytes));
            } else {
                return Err(GraphManifestError::NonRegularPath(path));
            }
        }
    }
    Ok(graph_fragment_set_digest(files.iter().map(
        |(path, mode, bytes)| (path.as_str(), mode.as_str(), bytes.as_slice()),
    )))
}
