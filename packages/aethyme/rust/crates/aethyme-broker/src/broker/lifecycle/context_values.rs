//! Small path, digest and environment helpers of the storage context.

use super::*;

pub(super) fn canonical_coordinator_db_path(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() || path.to_str().is_none() || path.as_os_str().len() > 4096 {
        return Err(
            "captured host-resource database path must be absolute, UTF-8, and bounded".into(),
        );
    }
    let canonical = std::fs::canonicalize(path).map_err(|error| {
        format!(
            "cannot resolve captured host-resource database {}: {error}",
            path.display()
        )
    })?;
    if !std::fs::metadata(&canonical)
        .map_err(|error| format!("cannot inspect captured host-resource database: {error}"))?
        .is_file()
    {
        return Err("captured host-resource database does not resolve to a regular file".into());
    }
    Ok(canonical)
}

pub(super) fn hex_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn environment_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(super) fn set_command_path(command: &mut Command, name: &str, path: Option<&Path>) {
    if let Some(path) = path {
        command.env(name, path);
    } else {
        command.env_remove(name);
    }
}
