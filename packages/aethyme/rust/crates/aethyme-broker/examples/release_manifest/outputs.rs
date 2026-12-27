//! Writing the manifest and checksum assets.

use super::*;

pub(super) fn write_outputs(options: &Options, manifest: &ReleaseManifest) -> Result<(), String> {
    let mut aggregate = String::new();
    for artifact in &manifest.artifacts {
        let archive = &artifact.archive;
        let digest = &artifact.sha256;
        let line = format!("{digest}  {archive}\n");
        fs::write(options.dist.join(format!("{archive}.sha256")), &line)
            .map_err(|error| format!("write checksum for {archive}: {error}"))?;
        aggregate.push_str(&line);
    }
    // Detached archives (the Windows zip) are checksummed beside the manifest
    // but never listed in it: released updaters reject a non-tarball entry.
    for target in DETACHED_RELEASE_TARGETS {
        let archive = release_archive_filename(&manifest.version, target);
        let (digest, _) = hash_file(&options.dist.join(&archive))?;
        let line = format!("{digest}  {archive}\n");
        fs::write(options.dist.join(format!("{archive}.sha256")), &line)
            .map_err(|error| format!("write checksum for {archive}: {error}"))?;
        aggregate.push_str(&line);
    }
    let installer_name = &manifest.installer.filename;
    let installer_digest = &manifest.installer.sha256;
    let installer_line = format!("{installer_digest}  {installer_name}\n");
    fs::write(
        options.dist.join(format!("{installer_name}.sha256")),
        &installer_line,
    )
    .map_err(|error| format!("write checksum for {installer_name}: {error}"))?;
    aggregate.push_str(&installer_line);
    fs::write(options.dist.join("SHA256SUMS"), aggregate)
        .map_err(|error| format!("write SHA256SUMS: {error}"))?;
    let mut encoded =
        serde_json::to_vec_pretty(manifest).map_err(|error| format!("encode manifest: {error}"))?;
    encoded.push(b'\n');
    fs::write(&options.output, encoded)
        .map_err(|error| format!("write {}: {error}", options.output.display()))
}
