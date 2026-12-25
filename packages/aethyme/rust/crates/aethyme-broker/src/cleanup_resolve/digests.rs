//! The authorized ignored paths and SHA-256.

use super::*;

/// Directory disposal is authorized by the bound policy and freshly checked
/// classification. Keep every standalone ignored path in the proof, even when
/// policy calls it disposable output; new standalone files must still refuse.
pub(super) fn authorization_ignored_paths(paths: &[IgnoredPath]) -> Vec<IgnoredPath> {
    paths
        .iter()
        .filter(|path| path.classification != IgnoredPathClassification::DisposableDirectory)
        .cloned()
        .collect()
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
