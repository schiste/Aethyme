//! Digests of the repository's deployed state.

use super::*;

pub fn repository_state_digest(
    repo: &Path,
    mode: RepositoryDeploymentMode,
) -> Result<String, String> {
    let mut hasher = Sha256::new();
    for relative in repository_managed_paths(mode) {
        hasher.update(relative.as_bytes());
        let path = repo.join(&relative);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => hasher.update(b"symlink"),
            Ok(metadata) if metadata.is_file() => {
                hasher.update(b"file");
                hasher
                    .update(std::fs::read(&path).map_err(|error| format!("{relative}: {error}"))?);
            }
            Ok(_) => hasher.update(b"other"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => hasher.update(b"missing"),
            Err(error) => return Err(format!("{relative}: {error}")),
        }
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn read_repository_schema(
    repo: &Path,
    mode: RepositoryDeploymentMode,
) -> Result<Option<u32>, String> {
    let relative = mode.marker_path();
    let path = repo.join(relative);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{relative}: {error}")),
    };
    let marker: RepositoryMarker = serde_json::from_slice(&bytes)
        .map_err(|error| format!("{relative} is not a valid repository marker: {error}"))?;
    Ok(Some(marker.schema_version))
}

/// Digest of the gate definitions in whichever format they are written
/// (#1223): the TOML file's bytes as before, or a YAML file's bytes.
pub(super) fn gate_definition_digest(repo: &Path) -> Result<Option<String>, String> {
    match aethyme_config::resolve_config_path(&repo.join(aethyme_config::CONFIG_DIR), "gates") {
        Ok(Some(path)) => {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            file_digest_if_present(repo, &format!("{}/{name}", aethyme_config::CONFIG_DIR))
        }
        Ok(None) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn file_digest_if_present(repo: &Path, relative: &str) -> Result<Option<String>, String> {
    let bytes = match std::fs::read(repo.join(relative)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{relative}: {error}")),
    };
    Ok(Some(format!("{:x}", Sha256::digest(bytes))))
}
