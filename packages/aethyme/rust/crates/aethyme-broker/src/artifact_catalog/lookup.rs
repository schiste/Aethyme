//! Looking a directory name up in the built-in catalog.

use super::*;

fn configured(name: &str, extras: &[String]) -> bool {
    extras
        .iter()
        .any(|candidate| is_safe_artefact_directory_name(candidate) && candidate == name)
}

/// Whether a reviewed path may propose `name`: any built-in entry, plus
/// configured names. Configuration never removes a built-in name.
pub(crate) fn is_catalogued(name: &str, extras: &[String]) -> bool {
    CATALOG.iter().any(|kind| kind.name == name) || configured(name, extras)
}

/// The witness the unattended sweep requires for `name`, if it may sweep it
/// at all. Built-in entries keep their built-in witness even when a
/// configuration repeats the name, so configuration cannot weaken one; a
/// configured name is an explicit opt-in and is witnessed by being non-empty.
pub(crate) fn unattended_witness(name: &str, extras: &[String]) -> Option<ArtifactWitness> {
    match CATALOG.iter().find(|kind| kind.name == name) {
        Some(kind) if kind.unattended => Some(kind.witness),
        Some(_) => configured(name, extras).then_some(ArtifactWitness::NonEmptyDirectory),
        None => configured(name, extras).then_some(ArtifactWitness::NonEmptyDirectory),
    }
}

/// Whether `name` is a built-in entry that only reviewed paths may remove.
pub(crate) fn is_reviewed_only(name: &str, extras: &[String]) -> bool {
    CATALOG
        .iter()
        .any(|kind| kind.name == name && !kind.unattended)
        && !configured(name, extras)
}
