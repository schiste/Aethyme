//! Whether a change between two commits changes how files resolve.
//!
//! A tsconfig, `package.json` or Python root marker changes it whenever it
//! differs. A `Cargo.toml` or `composer.json` only when a field resolution
//! reads differs (names, library and binary paths, workspace members,
//! PSR-4 maps), compared parsed, so a version bump, a dependency edit or a
//! comment changes nothing. A manifest that cannot be read or parsed on
//! either side counts as changed.

use std::collections::BTreeSet;
use std::path::Path;

use aethyme_graph_indexer::import_map::{
    BlobReader, affects_resolution, is_signed_manifest, manifest_signature,
};

use crate::main_graph::CatFile;
use crate::phase_telemetry;
use crate::push_related::tree_oids;

/// The first of `paths` whose change from `from` to `to` changes resolution.
pub(crate) fn changed_resolution(
    main_root: &Path,
    from: &str,
    to: &str,
    paths: &[&str],
) -> Option<String> {
    let _span = phase_telemetry::span("resolution_change_compare");
    let candidates: BTreeSet<&str> = paths
        .iter()
        .copied()
        .filter(|path| affects_resolution(path))
        .collect();
    if let Some(other) = candidates.iter().find(|path| !is_signed_manifest(path)) {
        return Some((*other).to_string());
    }
    let manifests: Vec<&str> = candidates.into_iter().collect();
    if manifests.is_empty() {
        return None;
    }
    // Unreadable means changed: the check must not pass on a manifest it
    // could not compare.
    compare(main_root, from, to, &manifests).unwrap_or_else(|| Some(manifests[0].to_string()))
}

fn compare(main_root: &Path, from: &str, to: &str, manifests: &[&str]) -> Option<Option<String>> {
    let before = tree_oids(main_root, from, manifests).ok()?;
    let after = tree_oids(main_root, to, manifests).ok()?;
    let mut reader = CatFile::spawn(main_root).ok()?;
    for path in manifests {
        let old = before
            .iter()
            .find(|(name, _)| name == path)
            .map(|(_, oid)| *oid);
        let new = after
            .iter()
            .find(|(name, _)| name == path)
            .map(|(_, oid)| *oid);
        let changed = match (old, new) {
            (None, None) => false,
            (Some(a), Some(b)) if a == b => false,
            (Some(a), Some(b)) => {
                let blobs = reader.read_blobs(&[a, b]).ok()?;
                let sign = |bytes: &Vec<u8>| manifest_signature(path, bytes);
                match (sign(&blobs[0]), sign(&blobs[1])) {
                    (Some(x), Some(y)) => x != y,
                    _ => true,
                }
            }
            _ => true,
        };
        if changed {
            return Some(Some((*path).to_string()));
        }
    }
    Some(None)
}
