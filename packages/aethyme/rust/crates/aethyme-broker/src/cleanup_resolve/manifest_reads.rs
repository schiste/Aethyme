//! Reading a manifest and checking its plain values.

use super::*;

pub(super) fn checked_archived_file_bytes(files: &[ArchivedFile]) -> Option<u64> {
    files
        .iter()
        .try_fold(0_u64, |total, file| total.checked_add(file.bytes))
}

pub(super) fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn valid_git_object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn read_recovery_manifest(path: &Path) -> Result<Vec<u8>, String> {
    let (file, metadata) = open_regular_file_no_follow(path)
        .map_err(|error| format!("cannot safely open manifest: {error}"))?;
    if metadata.len() > MAX_RECOVERY_MANIFEST_BYTES {
        return Err("manifest exceeds the ownership check byte bound".into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_RECOVERY_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read manifest: {error}"))?;
    if bytes.len() as u64 > MAX_RECOVERY_MANIFEST_BYTES {
        return Err("manifest grew beyond the ownership check byte bound".into());
    }
    Ok(bytes)
}
