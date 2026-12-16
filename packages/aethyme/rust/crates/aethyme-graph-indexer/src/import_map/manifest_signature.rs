//! The part of a `Cargo.toml` or `composer.json` that decides how files
//! resolve. Two manifests with the same signature resolve every file alike, so
//! a version bump, a dependency edit or a comment is not a resolution change.
//!
//! The signature is not a second reader: it is the debug form of what the
//! resolver itself reads ([`super::rust_cargo::parse_cargo`] and
//! [`super::php_model::psr4_of`]), so the two cannot diverge.

use super::file_name;
use super::php_model::psr4_of;
use super::rust_cargo::{Dep, parse_cargo};

/// Whether `path` is a manifest whose resolution fields [`manifest_signature`]
/// can compare.
pub fn is_signed_manifest(path: &str) -> bool {
    matches!(file_name(path), "Cargo.toml" | "composer.json")
}

/// The resolution-relevant content of a manifest; `None` when it cannot be
/// parsed, which callers treat as "changed".
pub fn manifest_signature(path: &str, bytes: &[u8]) -> Option<String> {
    if file_name(path) == "composer.json" {
        return psr4_of(path, bytes).map(|entries| format!("{entries:?}"));
    }
    let mut manifest = parse_cargo(path, bytes).ok()?;
    // A dependency named only by version changes nothing a file resolves to
    // (it stays an external package); the head's own manifest is read when
    // classifying the files the change touches.
    if let Some(package) = manifest.package.as_mut() {
        package.deps.retain(|_, dep| *dep != Dep::default());
    }
    Some(format!("{manifest:?}"))
}
