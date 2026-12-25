//! Whether an object is still the one that was seen.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn verify_same(
    expected: &libc::stat,
    actual: &libc::stat,
    path: &Path,
) -> Result<(), CacheGcFsError> {
    if fs::same_identity(expected, actual) {
        Ok(())
    } else {
        Err(CacheGcFsError::new(
            "identity_changed",
            format!(
                "{} changed during cache inspection or removal",
                path.display()
            ),
        ))
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn verify_same_object(
    expected: &libc::stat,
    actual: &libc::stat,
    path: &Path,
) -> Result<(), CacheGcFsError> {
    if identity(expected) == identity(actual) && fs::file_type(expected) == fs::file_type(actual) {
        Ok(())
    } else {
        Err(CacheGcFsError::new(
            "identity_changed",
            format!("{} was replaced during cache removal", path.display()),
        ))
    }
}
