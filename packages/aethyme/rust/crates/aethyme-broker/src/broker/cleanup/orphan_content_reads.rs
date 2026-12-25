//! Bounded reads of names, files and links in orphan residue.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn read_orphan_directory_names(
    fd: RawFd,
    budget: &mut OrphanResidueBudget,
) -> Result<Vec<String>, String> {
    let mut stream = OrphanDirectoryEntries::open(fd)
        .map_err(|error| format!("cannot list pinned residue directory: {error}"))?;
    let mut names = Vec::new();
    loop {
        budget.check_deadline()?;
        let Some(name) = stream
            .next_name()
            .map_err(|error| format!("cannot read pinned residue directory: {error}"))?
        else {
            break;
        };
        if name == "." || name == ".." {
            continue;
        }
        budget.record_name(name.as_bytes().len())?;
        let name = name.into_string().map_err(|_| {
            "orphan residue contains a non-UTF-8 path; preserved it for inspection".to_string()
        })?;
        if name.is_empty() || name.contains('/') {
            return Err("orphan residue contains an invalid path component".into());
        }
        names.push(name);
    }
    names.sort();
    Ok(names)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn hash_regular_file_at(
    root: &PinnedOrphanRoot,
    parent_fd: RawFd,
    name: &CString,
    expected: OrphanFsMetadata,
    object_id_len: usize,
    deadline: std::time::Instant,
) -> Result<String, String> {
    let mut file = open_regular_file_at(parent_fd, name)
        .map_err(|error| format!("cannot safely open tracked residue: {error}"))?;
    let before = file
        .metadata()
        .map_err(|error| format!("cannot inspect opened tracked residue: {error}"))?;
    if !before.is_file()
        || unix_file_identity(&before) != (expected.device, expected.inode)
        || before.len() != expected.size
        || before.mode() as u32 != expected.mode
        || filesystem_identity(file.as_raw_fd()).map_err(|error| error.to_string())?
            != root.filesystem_identity
        || mount_identity(file.as_raw_fd()).map_err(|error| error.to_string())?
            != root.mount_identity
    {
        return Err("tracked residue changed while it was opened; preserved it".into());
    }
    let mut hasher = OrphanBlobHasher::new(object_id_len, expected.size)?;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        if std::time::Instant::now() >= deadline {
            return Err("orphan residue inventory exceeded its time budget".into());
        }
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("cannot read tracked residue: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let after = file
        .metadata()
        .map_err(|error| format!("cannot recheck tracked residue: {error}"))?;
    if unix_file_identity(&after) != (expected.device, expected.inode)
        || after.len() != expected.size
        || after.mode() as u32 != expected.mode
    {
        return Err("tracked residue changed during inspection; preserved it".into());
    }
    let named = stat_at(parent_fd, name)
        .map_err(|error| format!("cannot recheck tracked residue binding: {error}"))?;
    if !named.is_some_and(|entry| {
        (entry.device, entry.inode) == (expected.device, expected.inode)
            && entry.mode == expected.mode
            && entry.size == expected.size
    }) {
        return Err("tracked residue binding changed during inspection; preserved it".into());
    }
    Ok(hasher.finish())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn hash_symlink_at(
    root: &PinnedOrphanRoot,
    parent_fd: RawFd,
    name: &CString,
    expected: OrphanFsMetadata,
    object_id_len: usize,
) -> Result<String, String> {
    let mut target = vec![0_u8; 16 * 1024];
    // SAFETY: the parent descriptor is pinned, the component is NUL-terminated,
    // and readlinkat reads the target bytes without following them.
    let length = unsafe {
        libc::readlinkat(
            parent_fd,
            name.as_ptr(),
            target.as_mut_ptr().cast(),
            target.len(),
        )
    };
    if length < 0 {
        return Err(format!(
            "cannot read tracked symlink: {}",
            std::io::Error::last_os_error()
        ));
    }
    let length = length as usize;
    if length == target.len() {
        return Err("tracked symlink target exceeds the inspection bound".into());
    }
    let after = stat_at(parent_fd, name)
        .map_err(|error| format!("cannot recheck tracked symlink: {error}"))?
        .ok_or_else(|| "tracked symlink disappeared during inspection".to_string())?;
    if (after.device, after.inode) != (expected.device, expected.inode)
        || !mode_has_type(after.mode, libc::S_IFLNK)
        || after.device != root.identity.0
    {
        return Err("tracked symlink changed during inspection; preserved it".into());
    }
    let mut hasher = OrphanBlobHasher::new(object_id_len, length as u64)?;
    hasher.update(&target[..length]);
    Ok(hasher.finish())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn read_bounded_regular_file_at(
    root: &PinnedOrphanRoot,
    parent_fd: RawFd,
    name: &CString,
    expected: OrphanFsMetadata,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    let file = open_regular_file_at(parent_fd, name)
        .map_err(|error| format!("cannot safely open cleanup witness: {error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("cannot inspect cleanup witness: {error}"))?;
    if !metadata.is_file()
        || unix_file_identity(&metadata) != (expected.device, expected.inode)
        || metadata.len() > max_bytes
        || filesystem_identity(file.as_raw_fd()).map_err(|error| error.to_string())?
            != root.filesystem_identity
        || mount_identity(file.as_raw_fd()).map_err(|error| error.to_string())?
            != root.mount_identity
    {
        return Err("cleanup witness is not the expected bounded regular file".into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read cleanup witness: {error}"))?;
    let after = stat_at(parent_fd, name)
        .map_err(|error| format!("cannot recheck cleanup witness: {error}"))?
        .ok_or_else(|| "cleanup witness disappeared during inspection".to_string())?;
    if bytes.len() as u64 > max_bytes
        || (after.device, after.inode) != (expected.device, expected.inode)
        || after.size != metadata.len()
        || !mode_has_type(after.mode, libc::S_IFREG)
    {
        return Err("cleanup witness changed during inspection".into());
    }
    Ok(bytes)
}
