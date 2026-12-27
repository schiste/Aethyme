//! Reading the record file.

use super::*;

pub(super) fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// The record's current entries. An error means it is absent or unusable.
pub(super) fn read_record(path: &Path, now_ms: i64) -> io::Result<BTreeMap<String, Verified>> {
    let bytes = read_bounded(path)?;
    let record: Record = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if record.version != RECORD_VERSION {
        return Err(io::Error::other("another record format"));
    }
    let mut entries = record.entries;
    entries.retain(|_, verified| {
        let age = now_ms.saturating_sub(verified.verified_at_ms);
        (0..=millis(MAX_AGE)).contains(&age)
    });
    Ok(entries)
}

#[cfg(unix)]
fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let owner = unsafe { libc::geteuid() };
    if !metadata.is_file()
        // Zero links: another pass replaced the record since the open.
        || metadata.nlink() > 1
        || metadata.uid() != owner
        || metadata.mode() & 0o022 != 0
        || metadata.len() > MAX_RECORD_BYTES
    {
        return Err(io::Error::other("not a private regular record"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(io::Error::other("the record is too large"));
    }
    Ok(bytes)
}
