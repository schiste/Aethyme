//! File modes across platforms.

use super::*;

#[cfg(unix)]
pub(super) fn file_mode(metadata: &std::fs::Metadata) -> String {
    use std::os::unix::fs::PermissionsExt;
    if metadata.permissions().mode() & 0o111 == 0 {
        "100644".into()
    } else {
        "100755".into()
    }
}

#[cfg(not(unix))]
pub(super) fn file_mode(_metadata: &std::fs::Metadata) -> String {
    "100644".into()
}

pub(super) fn set_mode(path: &Path, mode: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let permissions = if mode == "100755" { 0o755 } else { 0o644 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(permissions))
            .map_err(|error| format!("set graph output mode: {error}"))?;
    }
    Ok(())
}
