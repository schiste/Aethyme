//! Upgrade state paths and their checks.

use super::*;

pub(super) fn journal_path(repo: &Path, plan_digest: &str) -> Result<PathBuf, String> {
    Ok(upgrade_state_dir(repo)?.join(format!("{plan_digest}.rollback.json")))
}

pub(super) fn ensure_private_directory(path: &Path) -> Result<(), String> {
    if let Ok(metadata) = std::fs::symlink_metadata(path)
        && (metadata.file_type().is_symlink() || !metadata.is_dir())
    {
        return Err(format!(
            "upgrade state path {} must be a directory",
            path.display()
        ));
    }
    std::fs::create_dir_all(path)
        .map_err(|error| format!("create upgrade state directory {}: {error}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("protect upgrade state directory: {error}"))?;
    }
    Ok(())
}

pub(super) fn set_private_file_mode(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("protect upgrade state file {}: {error}", path.display()))?;
    }
    Ok(())
}

pub(super) fn validate_plan_digest(plan_digest: &str) -> Result<(), String> {
    if plan_digest.len() != 64 || !plan_digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("plan digest must be the full 64-character SHA-256".into());
    }
    Ok(())
}
