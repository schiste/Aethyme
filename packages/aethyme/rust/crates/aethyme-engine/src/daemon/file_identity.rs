//! The client side of the daemon socket.

use super::*;

pub(super) fn runtime_directory_identity(path: &Path) -> Result<RuntimeDirectoryIdentity, String> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::symlink_metadata(path).map_err(|error| {
        format!(
            "inspect managed runtime directory {}: {error}",
            path.display()
        )
    })?;
    if !is_private_directory_metadata(&metadata)
        || fs::canonicalize(path).ok().as_deref() != Some(path)
    {
        return Err(format!(
            "managed runtime directory is not a private real directory: {}",
            path.display()
        ));
    }
    Ok(RuntimeDirectoryIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        uid: metadata.uid(),
        mode: metadata.mode(),
    })
}

pub(super) fn runtime_executable_identity(path: &Path) -> std::io::Result<RuntimeFileIdentity> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::symlink_metadata(path)?;
    // SAFETY: `geteuid` has no preconditions and only reads this process's effective UID.
    let uid = unsafe { libc::geteuid() };
    if !metadata.is_file()
        || metadata.uid() != uid
        || metadata.nlink() != 1
        || metadata.mode() & 0o111 == 0
        || metadata.mode() & 0o022 != 0
        || fs::canonicalize(path)? != path
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "managed runtime executable is not a protected unique file: {}",
                path.display()
            ),
        ));
    }
    Ok(RuntimeFileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        links: metadata.nlink(),
        length: metadata.len(),
        mode: metadata.mode(),
        modified_seconds: metadata.mtime(),
        modified_nanoseconds: metadata.mtime_nsec(),
        changed_seconds: metadata.ctime(),
        changed_nanoseconds: metadata.ctime_nsec(),
    })
}

pub(super) fn runtime_binary_digest(
    path: &Path,
    expected: RuntimeFileIdentity,
    budget: &RuntimeValidationBudget,
) -> Result<(String, u64), String> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    let file = options
        .open(path)
        .map_err(|error| format!("open managed runtime binary {}: {error}", path.display()))?;
    let before = file.metadata().map_err(|error| error.to_string())?;
    if !same_runtime_file_identity(&before, expected) || before.len() > MAX_RUNTIME_BINARY_BYTES {
        return Err("managed runtime executable changed or exceeds the hash budget".into());
    }
    let mut hash = Sha256::new();
    let mut reader = (&file).take(MAX_RUNTIME_BINARY_BYTES + 1);
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        budget.remaining_time()?;
        let count = reader
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        total = total.saturating_add(count as u64);
        if total > MAX_RUNTIME_BINARY_BYTES {
            return Err("managed runtime executable grew beyond the hash budget".into());
        }
        hash.update(&buffer[..count]);
    }
    budget.remaining_time()?;
    let after = file.metadata().map_err(|error| error.to_string())?;
    let named = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if total != expected.length
        || !same_runtime_file_identity(&after, expected)
        || !same_runtime_file_identity(&named, expected)
    {
        return Err("managed runtime executable changed during hashing".into());
    }
    Ok((format!("{:x}", hash.finalize()), total))
}

fn same_runtime_file_identity(metadata: &fs::Metadata, expected: RuntimeFileIdentity) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.is_file()
        && metadata.dev() == expected.device
        && metadata.ino() == expected.inode
        && metadata.nlink() == expected.links
        && metadata.len() == expected.length
        && metadata.mode() == expected.mode
        && metadata.mtime() == expected.modified_seconds
        && metadata.mtime_nsec() == expected.modified_nanoseconds
        && metadata.ctime() == expected.changed_seconds
        && metadata.ctime_nsec() == expected.changed_nanoseconds
}
