//! Reading and writing the install receipt.

use super::*;

pub(super) fn read_receipt(path: &Path) -> Result<InstallReceipt, String> {
    let bytes = read_bounded_file(path, MAX_MANIFEST_BYTES)?;
    let receipt: InstallReceipt = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse {}: {error}", path.display()))?;
    receipt.validate().map_err(|error| error.to_string())?;
    Ok(receipt)
}

pub(super) fn write_receipt(receipt: &InstallReceipt) -> Result<(), String> {
    fs::create_dir_all(&receipt.managed_root)
        .map_err(|error| format!("create {}: {error}", receipt.managed_root.display()))?;
    let destination = receipt.managed_root.join(INSTALL_RECEIPT_FILENAME);
    let mut bytes = serde_json::to_vec_pretty(receipt)
        .map_err(|error| format!("encode install receipt: {error}"))?;
    bytes.push(b'\n');
    let mut temporary = tempfile::NamedTempFile::new_in(&receipt.managed_root)
        .map_err(|error| format!("create install receipt temp file: {error}"))?;
    temporary
        .write_all(&bytes)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|error| format!("write install receipt: {error}"))?;
    temporary
        .persist(&destination)
        .map_err(|error| format!("publish {}: {}", destination.display(), error.error))?;
    sync_directory(&receipt.managed_root)
}

pub(super) fn sync_directory(path: &Path) -> Result<(), String> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("sync directory {}: {error}", path.display()))
}
