//! Decoding the root marker and naming its parts.

use super::*;

pub(super) fn decode_directory_identity(bytes: &[u8]) -> io::Result<DirectoryIdentity> {
    if bytes.is_empty() || bytes.len() > MAX_ROOT_IDENTITY_BYTES {
        return Err(invalid_record(
            "captured preparation-cache root identity is invalid",
        ));
    }
    let identity: DirectoryIdentity = serde_json::from_slice(bytes).map_err(|error| {
        invalid_record(&format!("captured root identity is malformed: {error}"))
    })?;
    identity.validate()?;
    if identity.encode()? != bytes {
        return Err(invalid_record(
            "captured preparation-cache root identity is not canonical",
        ));
    }
    Ok(identity)
}

pub(super) fn decode_preparation_cache_root_marker(
    bytes: &[u8],
    expected_path: &Path,
    expected_identity: &DirectoryIdentity,
) -> io::Result<PreparationCacheRootMarker> {
    if bytes.is_empty() || bytes.len() > MAX_RECORD_BYTES as usize {
        return Err(invalid_record(
            "preparation-cache root marker has invalid size",
        ));
    }
    let marker: PreparationCacheRootMarker = serde_json::from_slice(bytes).map_err(|error| {
        invalid_record(&format!(
            "preparation-cache root marker is malformed: {error}"
        ))
    })?;
    if marker.schema != PREPARATION_ROOT_MARKER_SCHEMA
        || marker.version != PREPARATION_ROOT_MARKER_VERSION
        || marker.root_path != expected_path
        // The marker was read through this directory's own handle and names
        // this path, so its inode is what shows it was written here rather
        // than copied in. Live identities are still compared exactly elsewhere.
        || !marker.root_identity.same_inode(expected_identity)
        || !is_hex(&marker.nonce, 64, 64)
        || serde_json::to_vec(&marker)
            .map_err(|error| invalid_record(&format!("cannot validate root marker: {error}")))?
            != bytes
    {
        return Err(invalid_record(
            "preparation-cache root marker does not match its pinned directory",
        ));
    }
    Ok(marker)
}

pub(super) fn preparation_cache_child_component(nonce: &str) -> io::Result<CString> {
    if !is_hex(nonce, 64, 64) {
        return Err(invalid_record("preparation-cache root nonce is malformed"));
    }
    component(&format!(".aethyme-preparation-cache-{nonce}"))
}

pub(super) fn random_nonce() -> io::Result<String> {
    let mut bytes = [0_u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(encode_hex(&bytes))
}
