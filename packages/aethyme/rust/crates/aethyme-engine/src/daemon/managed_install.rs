//! The client side of the daemon socket.

use super::*;

pub(super) fn managed_bundle_location(
    original: &Path,
    resolved: &Path,
) -> Result<Option<(PathBuf, String)>, String> {
    let managed_marker = std::ffi::OsStr::new(".aethyme-managed");
    let mentions_managed_root = original
        .components()
        .chain(resolved.components())
        .any(|component| component.as_os_str() == managed_marker);
    let Some(directory) = resolved.parent() else {
        return if mentions_managed_root {
            Err("managed engine executable has no containing bundle".into())
        } else {
            Ok(None)
        };
    };
    let Some(versions) = directory.parent() else {
        return if mentions_managed_root {
            Err("managed engine executable has no versions directory".into())
        } else {
            Ok(None)
        };
    };
    if versions.file_name().and_then(|name| name.to_str()) != Some("versions") {
        return if mentions_managed_root {
            Err("managed engine executable is not in an immutable version bundle".into())
        } else {
            Ok(None)
        };
    }
    let Some(managed_root) = versions.parent() else {
        return Err("managed engine bundle has no installation root".into());
    };
    if managed_root.file_name().and_then(|name| name.to_str()) != Some(".aethyme-managed")
        || resolved.file_name().and_then(|name| name.to_str()) != Some("aethyme-engine-cli")
    {
        return Err("managed engine executable path is not a recognized runtime bundle".into());
    }
    let bundle_name = directory
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("managed engine bundle name is not UTF-8")?;
    validate_bundle_name(bundle_name).map_err(|error| error.to_string())?;
    Ok(Some((managed_root.to_path_buf(), bundle_name.to_string())))
}

pub(super) fn path_is_managed_install(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == std::ffi::OsStr::new(".aethyme-managed"))
        || path.parent().is_some_and(|parent| {
            fs::symlink_metadata(parent.join(".aethyme-managed")).is_ok()
                || fs::symlink_metadata(parent.join("install-receipt.json")).is_ok()
        })
}

pub(super) fn is_private_directory_metadata(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: `geteuid` has no preconditions and only reads this process's effective UID.
    let uid = unsafe { libc::geteuid() };
    metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o022 == 0
}
