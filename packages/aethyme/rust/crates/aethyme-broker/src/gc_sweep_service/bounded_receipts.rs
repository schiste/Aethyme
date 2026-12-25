//! Bounded receipt files.

use super::*;

pub(super) fn write_bounded_receipt(directory: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid("GC service receipt exceeds its write budget"));
    }
    let target = directory.join(name);
    match fs::symlink_metadata(&target) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(invalid("GC service receipt path is not a file"));
        }
        _ => {}
    }
    crate::atomic_file::with_synced_temporary(&target, bytes, |temporary| {
        fs::rename(temporary, &target)
    })?;
    fs::File::open(directory)?.sync_all()
}

pub(super) fn write_refresh_receipt(
    home: &Path,
    uuid: &str,
    outcome: &RefreshOutcome,
) -> io::Result<()> {
    let directory = expected_directory(home, uuid);
    if !fs::symlink_metadata(&directory).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(());
    }
    let bytes = serde_json::to_vec(outcome).map_err(io::Error::other)?;
    write_bounded_receipt(&directory, "last-refresh.json", &bytes)
}

pub(super) fn read_bounded_json(path: &Path, uid: u32) -> Option<Value> {
    read_receipt_bytes(path, uid)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}
