//! The Git file mode a fragment's permissions correspond to.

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
