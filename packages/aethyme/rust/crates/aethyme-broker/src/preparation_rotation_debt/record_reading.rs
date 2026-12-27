//! Reading debt records from the cache root.

use super::*;

/// Read the committed witness. A scratch file is not authority: publication
/// becomes real only when the fully-synced scratch is atomically renamed to
/// the committed name.
pub(crate) fn read(
    cache_root: &Path,
    repository: &str,
) -> io::Result<Option<RetainedRotationDebt>> {
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    let committed_name = RotationDebt::record_component(repository)?;
    let Some(file) = read_component(root.as_raw_fd(), &committed_name)? else {
        // A scratch file has no authority until atomic publication.
        return Ok(None);
    };
    let scratch_name = RotationDebt::scratch_component(repository)?;
    if read_component(root.as_raw_fd(), &scratch_name)?.is_some() {
        return Err(invalid_record(
            "committed rotation witness conflicts with an unpublished scratch",
        ));
    }
    decode_retained(file, repository, &root_identity).map(Some)
}

/// Read a committed debt, or promote a fully validated pre-publication
/// scratch record. A malformed scratch may only be discarded by `publish`
/// after it proves the original store is still at its exact source inode and
/// no retired or committed state exists.
pub(super) fn read_or_promote_scratch_with_root_guard(
    cache_root: &Path,
    repository: &str,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<Option<RetainedRotationDebt>> {
    match std::fs::symlink_metadata(cache_root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(invalid_record(
                "preparation cache root is not a real directory",
            ));
        }
        Ok(_) => {}
    }
    if let Some(retained) = read(cache_root, repository)? {
        return Ok(Some(retained));
    }

    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    let scratch_name = RotationDebt::scratch_component(repository)?;
    let Some(scratch) = read_component(root.as_raw_fd(), &scratch_name)? else {
        return Ok(None);
    };
    match serde_json::from_slice::<RotationDebt>(&scratch.bytes) {
        Ok(debt) => {
            debt.validate()?;
            if let Some(error) = unproven_renumbered_record(
                &debt.cache_root,
                &root_identity,
                "scratch rotation witness",
            ) {
                return Err(error);
            }
            if debt.repository != repository
                || !debt.cache_root.same_directory(&root_identity)
                || scratch.bytes != encode(&debt)?
            {
                return Err(invalid_record(
                    "scratch rotation witness does not match its cache root and repository",
                ));
            }
            validate_root()?;
            publish_with_root_guard(cache_root, debt, validate_root).map(Some)
        }
        Err(_) => {
            let store_name = component(repository)?;
            let original_store = directory_identity_at(root.as_raw_fd(), &store_name)?
                .ok_or_else(|| invalid_record("malformed scratch has no original cache store"))?;
            let proposed = RotationDebt::new(
                repository,
                &new_transaction_id(),
                root_identity,
                original_store,
            )?;
            validate_root()?;
            publish_with_root_guard(cache_root, proposed, validate_root).map(Some)
        }
    }
}

pub(super) fn has_fixed_retired_store(cache_root: &Path, repository: &str) -> io::Result<bool> {
    match std::fs::symlink_metadata(cache_root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(invalid_record(
                "preparation cache root is not a real directory",
            ));
        }
        Ok(_) => {}
    }
    let root = open_cache_root(cache_root)?;
    entry_exists(
        root.as_raw_fd(),
        &component(&format!("{repository}.retired"))?,
    )
}

pub(super) fn directory_names(
    directory: &File,
    max_entries: usize,
    deadline: Instant,
) -> io::Result<(Vec<OsString>, bool)> {
    let dot = CString::new(".").expect("constant is a valid C string");
    // SAFETY: directory is live; openat returns an independent descriptor for
    // the same pinned directory without traversing any child component.
    let fd = unsafe { libc::openat(directory.as_raw_fd(), dot.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is readable and uniquely transferred to fdopendir on success.
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        let error = io::Error::last_os_error();
        // SAFETY: fdopendir failed and did not take ownership of fd.
        unsafe { libc::close(fd) };
        return Err(error);
    }

    let mut names = Vec::new();
    loop {
        if Instant::now() >= deadline || names.len() >= max_entries {
            // SAFETY: stream is the unique live DIR* returned above.
            unsafe { libc::closedir(stream) };
            return Ok((names, false));
        }
        // SAFETY: errno is thread-local and writable before the readdir call.
        unsafe { *directory_errno_location() = 0 };
        // SAFETY: stream remains live and is closed only after copying the name.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            // SAFETY: errno is thread-local and readable on this thread.
            let errno = unsafe { *directory_errno_location() };
            // SAFETY: stream is uniquely owned and closed exactly once.
            unsafe { libc::closedir(stream) };
            if errno != 0 {
                return Err(io::Error::from_raw_os_error(errno));
            }
            return Ok((names, true));
        }
        // SAFETY: d_name is NUL-terminated and valid until the next readdir;
        // copy it before advancing the stream.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if name != b"." && name != b".." {
            names.push(OsString::from_vec(name.to_vec()));
        }
    }
}
