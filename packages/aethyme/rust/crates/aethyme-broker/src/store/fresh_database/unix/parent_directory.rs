//! Open and verify the parent directory.

use super::*;

pub(super) fn open_verified_parent(
    path: &Path,
    expected: Option<DirectoryIdentity>,
) -> Result<(File, DirectoryIdentity), BrokerError> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let file = options
        .open(path)
        .map_err(|source| io_error(path, source))?;
    let metadata = file.metadata().map_err(|source| io_error(path, source))?;
    let identity = directory_identity(&metadata);
    let uid = effective_uid();
    if !metadata.is_dir()
        || identity.uid != uid
        || metadata.mode() & 0o022 != 0
        || expected.is_some_and(|expected| expected != identity)
    {
        return Err(refusal(format!(
            "broker database parent has unsafe type, owner, permissions, or identity: {}",
            path.display()
        )));
    }
    let named = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    if named.file_type().is_symlink() || !named.is_dir() || directory_identity(&named) != identity {
        return Err(refusal("broker database parent changed while opening"));
    }
    Ok((file, identity))
}

pub(super) fn verify_parent(paths: &DbPaths) -> Result<(), BrokerError> {
    let (file, _identity) = open_verified_parent(&paths.parent_path, Some(paths.parent_identity))?;
    drop(file);
    Ok(())
}

fn directory_identity(metadata: &Metadata) -> DirectoryIdentity {
    DirectoryIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        uid: metadata.uid(),
    }
}

pub(super) fn effective_uid() -> u32 {
    // SAFETY: geteuid reads the effective UID and has no pointer arguments.
    unsafe { libc::geteuid() }
}
