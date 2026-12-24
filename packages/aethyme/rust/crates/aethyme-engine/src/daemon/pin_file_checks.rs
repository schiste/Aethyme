//! The client side of the daemon socket.

use super::*;

pub(super) fn validate_open_runtime_pin_file(
    file: File,
    path: &Path,
) -> std::io::Result<RuntimeBundlePin> {
    validate_open_runtime_pin_file_checked(file, path, validate_bundle_name)
}

pub(super) fn validate_open_runtime_pin_file_checked(
    file: File,
    path: &Path,
    validate_name: fn(&str) -> std::io::Result<()>,
) -> std::io::Result<RuntimeBundlePin> {
    use std::os::unix::fs::MetadataExt;
    let named = fs::symlink_metadata(path)?;
    let opened = file.metadata()?;
    // SAFETY: `geteuid` has no preconditions and only reads this process's effective UID.
    let uid = unsafe { libc::geteuid() };
    if !named.is_file()
        || !opened.is_file()
        || named.dev() != opened.dev()
        || named.ino() != opened.ino()
        || opened.uid() != uid
        || opened.nlink() != 1
        || opened.mode() & 0o077 != 0
        || fs::canonicalize(path)? != path
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "runtime pin is not a protected unique file",
        ));
    }
    let pin_directory = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "pin has no parent")
    })?;
    let managed_root = pin_directory
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "pin has no root"))?;
    validate_managed_root(managed_root)?;
    if pin_directory.file_name().and_then(|name| name.to_str()) != Some(RUNTIME_PIN_DIRECTORY) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "runtime pin path is outside the managed pin directory",
        ));
    }
    let bundle_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".lock"))
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid pin filename")
        })?;
    validate_name(bundle_name)?;
    Ok(RuntimeBundlePin {
        file,
        path: path.to_path_buf(),
        managed_root: managed_root.to_path_buf(),
        bundle_name: bundle_name.to_string(),
    })
}

pub(super) fn set_close_on_exec(fd: RawFd, enabled: bool) -> std::io::Result<()> {
    // SAFETY: `F_GETFD` takes the descriptor by value, dereferences no pointers, and reports invalid descriptors through errno.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let updated = if enabled {
        flags | libc::FD_CLOEXEC
    } else {
        flags & !libc::FD_CLOEXEC
    };
    // SAFETY: the caller holds this open descriptor; `F_SETFD` takes scalar arguments and dereferences no pointers.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, updated) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
