//! Whether the work in an archive has landed.

use super::*;

/// Whether an archive's content is proven landed: no uncommitted content,
/// and every commit it records is in its repository's default branch.
/// Commits are proven by this process's shared [`super::landing`] prover.
pub fn archive_landed(archive: &Path) -> Result<(), String> {
    archive_landing(archive).map_err(|refusal| refusal.to_string())
}

/// [`archive_landed`], saying whether a refusal is an answer (not landed)
/// or the lack of one (unproven).
pub fn archive_landing(archive: &Path) -> Result<(), Refusal> {
    archive_landing_with(archive, &mut super::super::landing::shared())
}

/// [`archive_landed`] with an explicit prover.
pub fn archive_landed_with(
    archive: &Path,
    prover: &mut super::super::landing::LandingProver,
) -> Result<(), String> {
    archive_landing_with(archive, prover).map_err(|refusal| refusal.to_string())
}

/// [`archive_landing`] with an explicit prover.
pub fn archive_landing_with(
    archive: &Path,
    prover: &mut super::super::landing::LandingProver,
) -> Result<(), Refusal> {
    read_manifest(archive)
        .map_err(Refusal::NotLanded)
        .and_then(|manifest| manifest_landing(&manifest, prover))
}
