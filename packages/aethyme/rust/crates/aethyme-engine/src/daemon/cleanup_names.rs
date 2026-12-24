//! The client side of the daemon socket.

use super::*;

pub(super) fn validate_bundle_name(bundle_name: &str) -> std::io::Result<()> {
    if bundle_name.len() > 160
        || !bundle_name.starts_with('v')
        || !bundle_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "runtime bundle name is not a bounded safe component",
        ));
    }
    Ok(())
}

pub(super) fn validate_cleanup_component(name: &str) -> std::io::Result<()> {
    if name.is_empty()
        || name.len() > 160
        || matches!(name, "." | "..")
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cleanup pin name is not a bounded safe component",
        ));
    }
    Ok(())
}

pub(super) fn validate_managed_root(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::symlink_metadata(path)?;
    // SAFETY: `geteuid` has no preconditions and only reads this process's effective UID.
    let uid = unsafe { libc::geteuid() };
    if path.file_name().and_then(|name| name.to_str()) != Some(".aethyme-managed")
        || !metadata.is_dir()
        || metadata.uid() != uid
        || metadata.mode() & 0o022 != 0
        || fs::canonicalize(path)? != path
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "managed runtime root is not a private real directory",
        ));
    }
    Ok(())
}
