//! Private directories and alias removal.

use super::*;

pub(super) fn uid() -> u32 {
    // SAFETY: `geteuid` has no preconditions.
    unsafe { libc::geteuid() }
}

/// Create `path` as a private directory when absent, then require it to be
/// a real directory (not a link) owned by this user and closed to others.
/// A refusal is its cause ([`crate::checkout_trash::errno_cause`], or
/// `not_private`). Two commands creating it at once both succeed: the one
/// that loses the `mkdir` sees `EEXIST` and checks the winner's directory.
pub(super) fn private_directory(path: &Path) -> Result<(), &'static str> {
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(crate::checkout_trash::errno_cause(&error)),
    }
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| crate::checkout_trash::errno_cause(&error))?;
    if !metadata.is_dir() || metadata.uid() != uid() || metadata.mode() & 0o077 != 0 {
        return Err("not_private");
    }
    Ok(())
}

/// Remove `alias` when it is still a symbolic link whose target is exactly
/// `run`; anything else at that path is left alone.
pub(crate) fn remove_alias(alias: &Path, run: &Path) -> bool {
    let still_ours = std::fs::symlink_metadata(alias)
        .is_ok_and(|metadata| metadata.file_type().is_symlink())
        && std::fs::read_link(alias).is_ok_and(|target| target == run);
    let removed = still_ours && std::fs::remove_file(alias).is_ok();
    if removed {
        crate::phase_telemetry::add("command_temp_alias_removed", Duration::ZERO);
    }
    removed
}
