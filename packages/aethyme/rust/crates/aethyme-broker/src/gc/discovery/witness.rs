//! Recognising artifact directories by name and witness.

use super::*;

/// Classify a build directory found beneath `root`, if it is one.
#[cfg(test)]
pub(in super::super) fn artifact_witness_for(path: &Path) -> Option<ArtifactWitness> {
    artifact_witness_for_with_extras(path, &[])
}

/// Classify a directory the unattended lane may remove, if it is one. Names
/// the shared catalog reserves for reviewed paths never classify here.
pub(in super::super) fn artifact_witness_for_with_extras(
    path: &Path,
    extras: &[String],
) -> Option<ArtifactWitness> {
    let name = path.file_name()?.to_str()?;
    let witness = crate::artifact_catalog::unattended_witness(name, extras)?;
    witness.confirms(path).then_some(witness)
}

pub(in super::super) fn is_known_artifact_name(name: &str, extras: &[String]) -> bool {
    crate::artifact_catalog::unattended_witness(name, extras).is_some()
}
