//! Names, keys and slots of shared environments.

use super::SECOND_SLOT;
use crate::environments::spec::SharedSpec;
use sha2::{Digest, Sha256};
use std::io::Read;

pub(super) fn owner_name(spec: &SharedSpec) -> String {
    format!("{}@{}", spec.name, spec.reference)
}

/// Serializes pointer, alias, and lifecycle changes for one declared shared
/// environment across both ref and blue/green slot transitions. Exclusive
/// resource names are global, so hash both repository and shared name.
pub(super) fn shared_operation_key(repository: &str, name: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"aethyme-shared-operation/v1\0");
    digest.update((repository.len() as u64).to_be_bytes());
    digest.update(repository.as_bytes());
    digest.update((name.len() as u64).to_be_bytes());
    digest.update(name.as_bytes());
    format!("aethyme-env-shared-redeploy:{:x}", digest.finalize())
}

/// The other slot's owner name.
pub(super) fn other_slot(owner: &str) -> String {
    match owner.strip_suffix(SECOND_SLOT) {
        Some(first) => first.to_string(),
        None => format!("{owner}{SECOND_SLOT}"),
    }
}

/// The stable alias host consumers use: the serving slot answers on it.
pub fn alias_host(repository: &str, name: &str, route_domain: &str) -> String {
    let repository: String = repository
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    format!(
        "{}.{repository}.shared.{route_domain}",
        name.replace('_', "-")
    )
    .to_ascii_lowercase()
}
