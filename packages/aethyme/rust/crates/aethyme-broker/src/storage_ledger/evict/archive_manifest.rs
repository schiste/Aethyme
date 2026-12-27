//! Reading an archive manifest for landing and holds.

use super::*;

/// An archive's landing (as [`archive_landed`]) and what its manifest
/// records it holds, from one read of the manifest. An unreadable manifest
/// holds [`ArchiveHolds::unreadable`].
pub fn archive_landing_and_holds(archive: &Path) -> (Result<(), String>, ArchiveHolds) {
    match read_manifest(archive) {
        Err(why) => (Err(why), ArchiveHolds::unreadable()),
        Ok(manifest) => (
            manifest_landing(&manifest, &mut super::super::landing::shared())
                .map_err(|refusal| refusal.to_string()),
            ArchiveHolds::from_manifest(&manifest),
        ),
    }
}

pub(super) fn manifest_landing(
    manifest: &Value,
    prover: &mut super::super::landing::LandingProver,
) -> Result<(), Refusal> {
    content_and_commits(manifest)
        .map_err(Refusal::NotLanded)
        .and_then(|(repository, commits)| prover.prove(&repository, &commits))
}

/// Why an archive-shaped directory without a readable manifest is kept: it
/// may be a real archive whose manifest was deleted, replaced by a link or
/// damaged.
pub const DAMAGED_ARCHIVE_REASON: &str =
    "manifest missing or unreadable; treat as an archive and inspect before removing";

/// An archive's parsed `manifest.json` (a regular file, never a link, at
/// most 32 MiB).
pub(super) fn read_manifest(archive: &Path) -> Result<Value, String> {
    let manifest_path = archive.join("manifest.json");
    let metadata = fs::symlink_metadata(&manifest_path)
        .ok()
        .filter(fs::Metadata::is_file)
        .ok_or(DAMAGED_ARCHIVE_REASON)?;
    if metadata.len() > 32 * 1024 * 1024 {
        return Err("manifest too large".into());
    }
    serde_json::from_slice(&fs::read(&manifest_path).map_err(|_| DAMAGED_ARCHIVE_REASON)?)
        .map_err(|error| format!("manifest invalid: {error}"))
}
