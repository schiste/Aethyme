//! Read the marker file.

use super::*;

pub(super) fn stat_at(directory: &File, name: &str) -> Result<Option<FileIdentity>, BrokerError> {
    let name_c = c_name(name)?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: name_c is NUL-terminated, stat is writable, and directory is
    // an open directory descriptor retained by this function.
    let result = unsafe {
        libc::fstatat(
            directory.as_raw_fd(),
            name_c.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(BrokerError::Io {
            path: PathBuf::from(name),
            source: error,
        });
    }
    // SAFETY: fstatat returned success and initialized the stat.
    let stat = unsafe { stat.assume_init() };
    let file_type_mode = checked_stat_identity_cast::<_, u32>(
        stat.st_mode,
        "repository UUID marker has an invalid file mode",
    )?;
    let identity = FileIdentity {
        device: checked_stat_identity_cast::<_, u64>(
            stat.st_dev,
            "repository UUID marker has an invalid device identity",
        )?,
        inode: checked_stat_identity_cast::<_, u64>(
            stat.st_ino,
            "repository UUID marker has an invalid inode identity",
        )?,
        uid: checked_stat_identity_cast::<_, u32>(
            stat.st_uid,
            "repository UUID marker has an invalid owner identity",
        )?,
        mode: file_type_mode & 0o777,
        links: checked_stat_identity_cast::<_, u64>(
            stat.st_nlink,
            "repository UUID marker has an invalid link count",
        )?,
        size: checked_stat_identity_cast::<_, u64>(
            stat.st_size,
            "repository UUID marker has an invalid size",
        )?,
    };
    let file_type_mask = checked_stat_identity_cast::<_, u32>(
        libc::S_IFMT,
        "repository UUID marker has an invalid file type mask",
    )?;
    let regular_file_type = checked_stat_identity_cast::<_, u32>(
        libc::S_IFREG,
        "repository UUID marker has an invalid regular-file type",
    )?;
    if file_type_mode & file_type_mask != regular_file_type {
        return Err(refusal(format!(
            "repository UUID marker entry {name:?} is not a regular file"
        )));
    }
    Ok(Some(identity))
}

pub(super) fn open_marker_file(
    directory: &File,
    name: &str,
    expected_links: u64,
) -> Result<Option<(String, FileIdentity)>, BrokerError> {
    let Some(named_before) = stat_at(directory, name)? else {
        return Ok(None);
    };
    let name_c = c_name(name)?;
    // SAFETY: name_c is NUL-terminated; openat returns a new descriptor or
    // -1, and the directory descriptor remains open.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name_c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(BrokerError::Io {
            path: PathBuf::from(name),
            source: io::Error::last_os_error(),
        });
    }
    // SAFETY: fd is a newly opened descriptor owned by this function.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let opened = file.metadata().map_err(|source| BrokerError::Io {
        path: PathBuf::from(name),
        source,
    })?;
    let identity = FileIdentity {
        device: opened.dev(),
        inode: opened.ino(),
        uid: opened.uid(),
        mode: opened.mode() & 0o777,
        links: opened.nlink(),
        size: opened.size(),
    };
    let file_size = usize::try_from(identity.size)
        .map_err(|_| refusal("repository UUID marker has an invalid size"))?;
    // SAFETY: `geteuid` takes no pointers and has no caller-side safety preconditions.
    let effective_uid = unsafe { libc::geteuid() };
    if !opened.is_file()
        || identity.uid != effective_uid
        || identity.mode != 0o600
        || identity.links != expected_links
        || file_size > MAX_MARKER_BYTES
        || identity != named_before
    {
        return Err(refusal(format!(
            "repository UUID marker entry {name:?} has unsafe owner, mode, links, size, or identity"
        )));
    }
    let mut bytes = Vec::with_capacity(file_size);
    (&mut file)
        .take((MAX_MARKER_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|source| BrokerError::Io {
            path: PathBuf::from(name),
            source,
        })?;
    let after = file.metadata().map_err(|source| BrokerError::Io {
        path: PathBuf::from(name),
        source,
    })?;
    let after_identity = FileIdentity {
        device: after.dev(),
        inode: after.ino(),
        uid: after.uid(),
        mode: after.mode() & 0o777,
        links: after.nlink(),
        size: after.size(),
    };
    if after_identity != identity || stat_at(directory, name)? != Some(identity) {
        return Err(refusal(format!(
            "repository UUID marker entry {name:?} changed while reading"
        )));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        refusal(format!(
            "repository UUID marker entry {name:?} is not UTF-8"
        ))
    })?;
    let value = text
        .strip_prefix(MARKER_HEADER)
        .and_then(|value| value.strip_suffix('\n'))
        .ok_or_else(|| {
            refusal(format!(
                "repository UUID marker entry {name:?} has invalid framing"
            ))
        })?;
    validate_uuid_v4(value)?;
    Ok(Some((value.to_owned(), identity)))
}

pub(in super::super) fn read_marker_file(
    directory: &File,
    name: &str,
    expected_links: u64,
) -> Result<Option<(String, FileIdentity)>, BrokerError> {
    open_marker_file(directory, name, expected_links)
}
