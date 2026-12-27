//! Building the manifest from the built archives.

use super::*;

pub(super) fn build_manifest(options: &Options) -> Result<ReleaseManifest, String> {
    let version = env!("CARGO_PKG_VERSION");
    if options.tag != format!("v{version}") {
        return Err(format!(
            "release tag {} does not match workspace version {version}",
            options.tag
        ));
    }
    if !matches!(options.source_sha.len(), 40 | 64)
        || !options
            .source_sha
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("--source-sha must be a full 40- or 64-character Git object id".into());
    }
    if !matches!(options.channel.as_str(), "stable" | "preview") {
        return Err("--channel must be stable or preview".into());
    }

    let mut artifacts = Vec::with_capacity(RELEASE_TARGETS.len());
    for target in RELEASE_TARGETS {
        let archive = release_archive_filename(version, target);
        let path = options.dist.join(&archive);
        let (sha256, size_bytes) = hash_file(&path)?;
        artifacts.push(ReleaseArtifact {
            archive,
            binaries: REQUIRED_RELEASE_BINARIES
                .iter()
                .map(|binary| (*binary).to_string())
                .collect(),
            sha256,
            size_bytes,
            target: (*target).to_string(),
        });
    }
    let installer_name = "install.sh";
    let (installer_sha256, installer_size_bytes) = hash_file(&options.dist.join(installer_name))?;

    let manifest = ReleaseManifest::new(
        version,
        options.source_sha.clone(),
        options.channel.clone(),
        artifacts,
        ReleaseInstaller {
            filename: installer_name.to_string(),
            sha256: installer_sha256,
            size_bytes: installer_size_bytes,
        },
    );
    manifest.validate()?;
    Ok(manifest)
}

pub(super) fn hash_file(path: &Path) -> Result<(String, u64), String> {
    let mut file =
        fs::File::open(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    let size = file
        .metadata()
        .map_err(|error| format!("stat {}: {error}", path.display()))?
        .len();
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| format!("read {}: {error}", path.display()))?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let encoded = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((encoded, size))
}
