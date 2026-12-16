//! Hashing the owner-only files: the aggregate digest and the diff of two
//! manifests. The listing format is documented in `owner_files`.

use std::collections::BTreeMap;
use std::path::Path;

use sha2::{Digest, Sha256};

pub(super) fn hash_file(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// The aggregate digest of `files` (see the module documentation).
pub fn aggregate(files: &BTreeMap<String, String>) -> String {
    let mut listing = String::new();
    for (path, hash) in files {
        listing.push_str(&format!("{hash}  {path}\n"));
    }
    format!("{:x}", Sha256::digest(listing.as_bytes()))
}

/// Paths added, removed or changed from `previous` to `current`, sorted.
pub fn changed(
    previous: &BTreeMap<String, String>,
    current: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut paths: Vec<String> = current
        .iter()
        .filter(|(path, hash)| previous.get(*path) != Some(hash))
        .map(|(path, _)| path.clone())
        .chain(
            previous
                .keys()
                .filter(|path| !current.contains_key(*path))
                .cloned(),
        )
        .collect();
    paths.sort();
    paths.dedup();
    paths
}
