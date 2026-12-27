//! Broad-risk paths and index postings.

use super::*;

pub(super) const TAG_PATH: u8 = b'p';

pub(super) const TAG_DIRECTORY: u8 = b'd';

pub(super) const TAG_REF: u8 = b'r';

/// The single broad-risk bucket (#662). Every answer depends on its version.
pub(super) const TAG_BROAD: u8 = b'b';

/// Repository-wide configuration and manifests at the repository root: a
/// change to one can affect any path, through the build or the tooling.
/// Provisional (D27); dynamic dependencies the index cannot see otherwise.
const BROAD_RISK_FILES: &[&[u8]] = &[
    b"Cargo.toml",
    b"Cargo.lock",
    b"rust-toolchain.toml",
    b"package.json",
    b"package-lock.json",
    b"pnpm-lock.yaml",
    b"yarn.lock",
    b"go.mod",
    b"go.sum",
    b"pyproject.toml",
    b"uv.lock",
    b"poetry.lock",
    b"requirements.txt",
    b"Gemfile",
    b"Gemfile.lock",
    b"Makefile",
    b".gitattributes",
    b".gitmodules",
    b".tool-versions",
];

/// Directories whose contents configure the whole repository.
const BROAD_RISK_DIRECTORIES: &[&[u8]] = &[b".aethyme/", b".github/workflows/"];

/// Whether a contribution with these changed paths is broad risk.
pub(super) fn is_broad_risk(changed: &[Vec<u8>]) -> bool {
    changed.len() > BROAD_RISK_PATHS
        || changed.iter().any(|path| {
            BROAD_RISK_FILES.contains(&path.as_slice())
                || BROAD_RISK_DIRECTORIES
                    .iter()
                    .any(|directory| path.starts_with(directory))
        })
}

pub(super) fn posting(tag: u8, bytes: &[u8]) -> Vec<u8> {
    let mut key = Vec::with_capacity(bytes.len() + 1);
    key.push(tag);
    key.extend_from_slice(bytes);
    key
}

/// A snapshot's entries: path to mode and content digest.
pub(super) type Entries = BTreeMap<Vec<u8>, (String, [u8; 32])>;

/// A retained snapshot's entries, or `None` if it cannot be read.
pub(super) fn snapshot_entries(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
) -> Result<Option<Entries>, ContextError> {
    let bytes = match read_object(store, &ObjectDigest::of_snapshot(id)) {
        Ok(bytes) => bytes,
        Err(ArchiveError::MissingObject { .. } | ArchiveError::CorruptObject { .. }) => {
            return Ok(None);
        }
        Err(other) => return Err(other.into()),
    };
    Ok(parse_manifest(&bytes)
        .filter(|snapshot| snapshot.manifest_bytes() == bytes)
        .map(|snapshot| {
            snapshot
                .entries()
                .iter()
                .map(|entry| {
                    (
                        entry.path().to_vec(),
                        (entry.kind().git_mode().to_string(), *entry.content_sha256()),
                    )
                })
                .collect()
        }))
}

pub(super) fn changed_paths(base: &Entries, result: &Entries) -> BTreeSet<Vec<u8>> {
    let mut changed = BTreeSet::new();
    for (path, entry) in result {
        if base.get(path) != Some(entry) {
            changed.insert(path.clone());
        }
    }
    for path in base.keys() {
        if !result.contains_key(path) {
            changed.insert(path.clone());
        }
    }
    changed
}
