//! What kind of enrollment a repository has.

use super::*;

pub(super) fn render_experience_status(
    source_repo: &Path,
    proposed_repo: &Path,
) -> Result<(), String> {
    let telemetry_relative = aethyme_enhance::telemetry::TELEMETRY_LOG_PATH;
    let telemetry_source = source_repo.join(telemetry_relative);
    match std::fs::symlink_metadata(&telemetry_source) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(format!(
                "{telemetry_relative} must be a regular non-symlink file when present"
            ));
        }
        Ok(metadata) => {
            if metadata.len() > JOURNAL_MAX_BYTES as u64 {
                return Err(format!(
                    "{telemetry_relative} exceeds the {} MiB remediation input limit",
                    JOURNAL_MAX_BYTES / 1024 / 1024
                ));
            }
            let bytes = std::fs::read(&telemetry_source)
                .map_err(|error| format!("read {telemetry_relative}: {error}"))?;
            atomic_write(&proposed_repo.join(telemetry_relative), &bytes)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("inspect {telemetry_relative}: {error}")),
    }
    for artifact in aethyme_enhance::telemetry::render_status_artifacts(proposed_repo)? {
        atomic_write(&proposed_repo.join(artifact.path), &artifact.bytes)?;
    }
    Ok(())
}

pub(super) fn detect_mode(repo: &Path) -> Option<RepositoryMode> {
    if detect_local_only_enrollment(repo) {
        Some(RepositoryMode::LocalOnly)
    } else if repo.join(CANONICAL_MARKER_PATH).is_file()
        || repo.join(".codex/skills/aethyme/SKILL.md").is_file()
        || std::fs::read_to_string(repo.join("AGENTS.md"))
            .map(|text| text.contains("Broker Coordination"))
            .unwrap_or(false)
    {
        Some(RepositoryMode::Canonical)
    } else {
        None
    }
}

pub(super) fn detect_local_only_enrollment(repo: &Path) -> bool {
    repo.join(aethyme_enhance::local::LOCAL_MARKER_PATH)
        .is_file()
        || repo.join(LOCAL_MARKER_PATH).is_file()
}

pub(super) fn managed_paths(mode: RepositoryMode) -> Vec<String> {
    aethyme_broker::repository_managed_paths(match mode {
        RepositoryMode::Canonical => aethyme_broker::RepositoryDeploymentMode::Canonical,
        RepositoryMode::LocalOnly => aethyme_broker::RepositoryDeploymentMode::LocalOnly,
    })
}
