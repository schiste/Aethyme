//! Where the receipt is kept, read and written.

use super::*;

pub fn directory(host_state: &Path) -> PathBuf {
    host_state.join(DIRECTORY)
}

pub fn path(host_state: &Path) -> PathBuf {
    directory(host_state).join(RECEIPT_FILE)
}

/// The receipt, or a fresh one when none exists or it cannot be read (an
/// unreadable receipt only costs one early routine).
pub fn read(host_state: &Path) -> Receipt {
    std::fs::read(path(host_state))
        .ok()
        .filter(|bytes| bytes.len() <= MAX_RECEIPT_BYTES)
        .and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok())
        .filter(|receipt| receipt.schema == SCHEMA)
        .unwrap_or_default()
}

/// Replace the receipt atomically (synced temporary, rename, synced
/// directory).
pub fn write(host_state: &Path, receipt: &mut Receipt) -> std::io::Result<()> {
    let directory = directory(host_state);
    std::fs::create_dir_all(&directory)?;
    crate::host_state::protect_host_state_path(&directory, true)?;
    let bytes = cap(receipt);
    let target = directory.join(RECEIPT_FILE);
    crate::atomic_file::with_synced_temporary(&target, &bytes, |temporary| {
        std::fs::rename(temporary, &target)
    })?;
    std::fs::File::open(&directory)?.sync_all()
}
