//! Setting reviewed file modes.

use super::*;

#[cfg(unix)]
pub(super) fn set_file_mode(path: &Path, mode: Option<&str>) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let permissions = match mode {
        Some("100755") => 0o755,
        Some("100644") | None => 0o644,
        Some(other) => return Err(format!("unsupported reviewed file mode {other}")),
    };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(permissions))
        .map_err(|error| format!("set reviewed output mode {}: {error}", path.display()))
}

#[cfg(not(unix))]
pub(super) fn set_file_mode(_path: &Path, _mode: Option<&str>) -> Result<(), String> {
    Ok(())
}
