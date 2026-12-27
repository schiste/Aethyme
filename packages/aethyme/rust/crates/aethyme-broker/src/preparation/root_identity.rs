//! The identity of the cache root.

use super::*;

pub(crate) fn preparation_cache_root_identity_matches(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
) -> bool {
    let Some(expected) = expected_root_identity else {
        return true;
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        rotation_debt::DirectoryIdentity::capture(cache_root)
            .and_then(|identity| identity.encode())
            .is_ok_and(|actual| actual == expected)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = cache_root;
        false
    }
}

pub(super) fn ensure_preparation_cache_root_identity(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
) -> Result<(), PreparationError> {
    if preparation_cache_root_identity_matches(cache_root, expected_root_identity) {
        return Ok(());
    }
    Err(PreparationError::StorageUnavailable {
        path: cache_root.to_path_buf(),
        reason: "preparation-cache root differs from the broker's captured identity".into(),
    })
}
