//! Open and verify directories by identity.

use super::*;

pub(in super::super) fn open_verified_directory(
    path: &Path,
) -> Result<(File, DirectoryIdentity), BrokerError> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let directory = options.open(path).map_err(|source| BrokerError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let metadata = directory.metadata().map_err(|source| BrokerError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let identity = DirectoryIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        uid: metadata.uid(),
    };
    // SAFETY: `geteuid` takes no pointers and has no caller-side safety preconditions.
    let effective_uid = unsafe { libc::geteuid() };
    if !metadata.is_dir() || identity.uid != effective_uid || metadata.mode() & 0o022 != 0 {
        return Err(refusal(format!(
            "Git common directory has unsafe type, owner, or permissions: {}",
            path.display()
        )));
    }
    verify_directory_name(path, identity)?;
    Ok((directory, identity))
}

pub(in super::super) fn verify_directory_name(
    path: &Path,
    expected: DirectoryIdentity,
) -> Result<(), BrokerError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| BrokerError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.dev() != expected.device
        || metadata.ino() != expected.inode
        || metadata.uid() != expected.uid
    {
        return Err(refusal(
            "Git common directory changed while verifying its UUID marker",
        ));
    }
    Ok(())
}

pub(super) fn c_name(name: &str) -> Result<CString, BrokerError> {
    CString::new(name).map_err(|_| refusal("repository UUID marker name contains NUL"))
}

pub(super) fn checked_stat_identity_cast<Source, Target>(
    value: Source,
    message: &'static str,
) -> Result<Target, BrokerError>
where
    Target: TryFrom<Source>,
{
    Target::try_from(value).map_err(|_| refusal(message))
}
