//! The client side of the daemon socket.

use super::*;

pub(super) fn try_exclusive_runtime_pin(
    managed_root: &Path,
    bundle_name: &str,
    validate_name: fn(&str) -> std::io::Result<()>,
) -> std::io::Result<RuntimeBundlePinAttempt> {
    validate_name(bundle_name)?;
    let Some(pin) = open_runtime_pin_file_if_present(managed_root, bundle_name, validate_name)?
    else {
        return Ok(RuntimeBundlePinAttempt::Missing);
    };
    match pin.file.try_lock() {
        Ok(()) => Ok(RuntimeBundlePinAttempt::Acquired(pin)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(RuntimeBundlePinAttempt::Busy),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

pub(super) fn open_runtime_pin_file(
    managed_root: &Path,
    bundle_name: &str,
    create: bool,
) -> std::io::Result<RuntimeBundlePin> {
    open_runtime_pin_file_checked(managed_root, bundle_name, create, validate_bundle_name)
}

pub(super) fn open_runtime_pin_file_checked(
    managed_root: &Path,
    bundle_name: &str,
    create: bool,
    validate_name: fn(&str) -> std::io::Result<()>,
) -> std::io::Result<RuntimeBundlePin> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};

    validate_name(bundle_name)?;

    validate_managed_root(managed_root)?;
    let pin_directory = managed_root.join(RUNTIME_PIN_DIRECTORY);
    if create {
        match std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&pin_directory)
        {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let pin_dir_metadata = match fs::symlink_metadata(&pin_directory) {
        Ok(metadata) => metadata,
        Err(error) if !create && error.kind() == std::io::ErrorKind::NotFound => {
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    // SAFETY: `geteuid` has no preconditions and only reads this process's effective UID.
    let uid = unsafe { libc::geteuid() };
    if !pin_dir_metadata.is_dir()
        || pin_dir_metadata.uid() != uid
        || pin_dir_metadata.mode() & 0o022 != 0
        || fs::canonicalize(&pin_directory)? != pin_directory
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "runtime pin directory is not a private real directory",
        ));
    }
    let path = pin_directory.join(format!("{bundle_name}.lock"));
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .mode(0o600);
    if create {
        options.create(true);
    }
    let file = options.open(&path)?;
    validate_open_runtime_pin_file_checked(file, &path, validate_name)
}

fn open_runtime_pin_file_if_present(
    managed_root: &Path,
    bundle_name: &str,
    validate_name: fn(&str) -> std::io::Result<()>,
) -> std::io::Result<Option<RuntimeBundlePin>> {
    let pin_directory = managed_root.join(RUNTIME_PIN_DIRECTORY);
    match fs::symlink_metadata(&pin_directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(_) => {}
    }
    match open_runtime_pin_file_checked(managed_root, bundle_name, false, validate_name) {
        Ok(pin) => Ok(Some(pin)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
