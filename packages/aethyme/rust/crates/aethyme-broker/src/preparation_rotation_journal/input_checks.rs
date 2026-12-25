//! Validating the inputs of a journal call.

use super::*;

pub(super) fn validate_inputs(
    cache_root: &Path,
    root_identity: &[u8],
    repository: &str,
    payload: &[u8],
) -> io::Result<()> {
    validate_root(cache_root, root_identity)?;
    validate_repository(repository)?;
    if payload.is_empty() || payload.len() > MAX_RECORD_BYTES {
        return Err(invalid_input("rotation debt payload has invalid size"));
    }
    Ok(())
}

pub(super) fn validate_root(cache_root: &Path, root_identity: &[u8]) -> io::Result<()> {
    root_path_bytes(cache_root)?;
    if root_identity.is_empty() || root_identity.len() > MAX_ROOT_IDENTITY_BYTES {
        return Err(invalid_input(
            "preparation cache root identity has invalid size",
        ));
    }
    Ok(())
}

pub(super) fn root_path_bytes(path: &Path) -> io::Result<&[u8]> {
    let bytes = path.as_os_str().as_bytes();
    if !path.is_absolute() || bytes.is_empty() || bytes.len() > MAX_ROOT_BYTES {
        return Err(invalid_input("preparation cache root path is invalid"));
    }
    Ok(bytes)
}

pub(super) fn validate_repository(repository: &str) -> io::Result<()> {
    if valid_repository(repository) {
        Ok(())
    } else {
        Err(invalid_input("rotation repository key is malformed"))
    }
}
