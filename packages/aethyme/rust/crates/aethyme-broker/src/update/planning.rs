//! Deciding what an update would do.

use super::*;

#[allow(clippy::too_many_arguments)]
pub fn build_update_plan(
    manifest_bytes: &[u8],
    channel: UpdateChannel,
    installation: InstallationProvenance,
    current_version: &str,
    target: &str,
    release_base_url: &str,
    manifest_url: &str,
    created_at_unix_ms: i64,
) -> Result<UpdatePlan, UpdateError> {
    let manifest: ReleaseManifest =
        serde_json::from_slice(manifest_bytes).map_err(UpdateError::ParseManifest)?;
    manifest.validate().map_err(UpdateError::InvalidManifest)?;
    if manifest.release_channel != channel.as_str() {
        return Err(UpdateError::ChannelMismatch {
            requested: channel.as_str().to_string(),
            actual: manifest.release_channel,
        });
    }
    let artifact = manifest
        .artifact_for_target(target)
        .ok_or_else(|| crate::intel_mac::missing_artifact(target, &manifest.version))?;
    let current = Version::parse(current_version)
        .map_err(|_| UpdateError::InvalidCurrentVersion(current_version.to_string()))?;
    let target_version = Version::parse(&manifest.version)
        .map_err(|_| UpdateError::InvalidTargetVersion(manifest.version.clone()))?;
    let (action, recommended_command) = if target_version < current {
        (UpdateAction::RefuseDowngrade, None)
    } else if target_version == current {
        (UpdateAction::UpToDate, None)
    } else {
        action_for_installation(installation.method, installation.manager_command.clone())
    };

    Ok(UpdatePlan {
        schema_version: UPDATE_PLAN_SCHEMA_VERSION,
        created_at_unix_ms,
        channel,
        manifest_sha256: sha256_bytes(manifest_bytes),
        manifest_url: manifest_url.to_string(),
        archive: archive_plan(artifact, release_base_url, &manifest.version),
        current_version: current_version.to_string(),
        target_version: manifest.version,
        source_sha: manifest.source_sha,
        compatibility: manifest.compatibility,
        installation,
        action,
        recommended_command,
    })
}

fn action_for_installation(
    method: InstallationMethod,
    manager_command: Option<String>,
) -> (UpdateAction, Option<String>) {
    match method {
        InstallationMethod::Homebrew => (
            UpdateAction::RunHomebrewUpgrade,
            Some(manager_command.unwrap_or_else(|| "brew upgrade aethyme".into())),
        ),
        InstallationMethod::Installer => (UpdateAction::ExecuteInstallerUpdate, None),
        InstallationMethod::Cargo => (UpdateAction::ReinstallFromCargo, manager_command),
        InstallationMethod::ManualArchive | InstallationMethod::Unknown => (
            UpdateAction::AdoptInstaller,
            Some(
                "curl -fsSL https://github.com/schiste/Aethyme/releases/latest/download/install.sh | sh"
                    .into(),
            ),
        ),
    }
}

fn archive_plan(
    artifact: &ReleaseArtifact,
    release_base_url: &str,
    version: &str,
) -> UpdateArchive {
    UpdateArchive {
        archive: artifact.archive.clone(),
        url: format!(
            "{}/releases/download/v{version}/{}",
            release_base_url.trim_end_matches('/'),
            artifact.archive
        ),
        sha256: artifact.sha256.clone(),
        size_bytes: artifact.size_bytes,
        target: artifact.target.clone(),
    }
}

/// The router and engine the installer-managed `current` link selects now,
/// as canonical paths inside the managed versions directory, for a running
/// executable that belongs to that managed install. `None` when the
/// executable is not installer-managed (Cargo, Homebrew, archives, tests), the
/// receipt is invalid, or the link resolves to the running executable itself.
/// The caller decides whether the answer is newer than the running build.
pub fn managed_installed_pair(executable: &Path) -> Option<(PathBuf, PathBuf)> {
    let executable = fs::canonicalize(executable).ok()?;
    let (_, receipt) = find_receipt(&executable)?;
    receipt.validate().ok()?;
    let versions = fs::canonicalize(&receipt.versions_dir).ok()?;
    if !executable.starts_with(&versions) {
        return None;
    }
    let router = fs::canonicalize(&receipt.router_path).ok()?;
    let engine = fs::canonicalize(&receipt.engine_path).ok()?;
    if router == executable
        || !router.starts_with(&versions)
        || !router.is_file()
        || !engine.is_file()
        || router.parent() != engine.parent()
    {
        return None;
    }
    Some((router, engine))
}
