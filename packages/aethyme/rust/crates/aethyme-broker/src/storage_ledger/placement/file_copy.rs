//! Copying files and flushing them to the device.

use super::*;

/// Every entry under `root` by relative path, never following a link, files
/// hashed by [`COPY_THREADS`] threads; `Ok(None)` when `deadline` passed
/// first.
pub(super) fn tree_entries(
    root: &Path,
    deadline: Instant,
) -> io::Result<Option<BTreeMap<PathBuf, Entry>>> {
    let Some(listing) = list_tree(root, deadline)? else {
        return Ok(None);
    };
    let hash = |file: &Listed, buffer: &mut [u8]| hash_file(&root.join(&file.relative), buffer);
    Ok(for_each_file(&listing.files, deadline, &hash)?.map(|digests| listing.entries(digests)))
}

/// Hand what was written to `file` (a file or a directory) to the device,
/// without waiting for the device's own write cache: `fsync(2)` on macOS,
/// where Rust's `sync_all` is `F_FULLFSYNC`, a flush of the device's whole
/// cache on every call (the one [`flush_device`] makes once per archive).
/// Elsewhere `sync_all` (Linux `fsync` already waits for the device).
pub(super) fn submit(file: &fs::File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: `file` owns a valid descriptor for the whole call.
        if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        file.sync_all()
    }
}

/// Make everything submitted to the volume holding `directory` durable,
/// that directory's entries included: `sync_all` on it, which is
/// `F_FULLFSYNC` on macOS (it empties the device's write cache, so it covers
/// every earlier [`submit`] on that volume).
pub(super) fn flush_device(directory: &Path) -> io::Result<()> {
    #[cfg(test)]
    if FLUSH_FAILURES_FOR_TEST.with(|cell| {
        let left = cell.get();
        cell.set(left.saturating_sub(1));
        left > 0
    }) {
        return Err(io::Error::other("the device flush failed (test)"));
    }
    sync_directory(directory)
}

/// Copy one file, hashing what it reads: its size and SHA-256 as read.
pub(super) fn copy_file(from: &Path, to: &Path, buffer: &mut [u8]) -> io::Result<(u64, [u8; 32])> {
    use sha2::Digest as _;
    use std::io::Write as _;
    let mut source = fs::File::open(from)?;
    let permissions = source.metadata()?.permissions();
    let mut destination = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    let mut hasher = sha2::Sha256::new();
    let mut bytes = 0_u64;
    loop {
        let read = source.read(buffer)?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        hasher.update(&buffer[..read]);
        destination.write_all(&buffer[..read])?;
    }
    destination.set_permissions(permissions)?;
    submit(&destination)?;
    Ok((bytes, hasher.finalize().into()))
}
