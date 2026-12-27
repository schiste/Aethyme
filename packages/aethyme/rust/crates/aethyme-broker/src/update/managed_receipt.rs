//! Finding the receipt of a managed installation.

use super::*;

pub(super) fn find_managed_install_receipt(
    original_executable: &Path,
    resolved_executable: &Path,
) -> Result<Option<InstallReceipt>, String> {
    use std::os::unix::fs::MetadataExt;

    let mut searched = Vec::new();
    for base in [original_executable, resolved_executable] {
        let Some(base_directory) = base.parent() else {
            continue;
        };
        for ancestor in base_directory.ancestors().take(8) {
            if searched
                .iter()
                .any(|path: &PathBuf| path.as_path() == ancestor)
            {
                continue;
            }
            searched.push(ancestor.to_path_buf());
            let canonical_ancestor = match fs::canonicalize(ancestor) {
                Ok(path) => path,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    continue;
                }
                Err(error) => {
                    return Err(format!(
                        "resolve executable parent directory {}: {error}",
                        ancestor.display()
                    ));
                }
            };
            if !fs::metadata(&canonical_ancestor)
                .map_err(|error| {
                    format!(
                        "inspect executable parent directory {}: {error}",
                        canonical_ancestor.display()
                    )
                })?
                .is_dir()
            {
                continue;
            }
            let receipt_paths = [
                canonical_ancestor.join(INSTALL_RECEIPT_FILENAME),
                canonical_ancestor
                    .join(".aethyme-managed")
                    .join(INSTALL_RECEIPT_FILENAME),
            ];
            for path in receipt_paths {
                let named = match fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => {
                        return Err(format!(
                            "inspect installation receipt {}: {error}",
                            path.display()
                        ));
                    }
                };
                // SAFETY: `geteuid` has no preconditions and only reads this process's effective UID.
                let uid = unsafe { libc::geteuid() };
                if !named.is_file()
                    || named.uid() != uid
                    || named.nlink() != 1
                    || named.mode() & 0o022 != 0
                    || named.len() > MAX_INSTALL_RECEIPT_BYTES
                    || fs::canonicalize(&path).ok().as_deref() != Some(path.as_path())
                {
                    return Err(format!(
                        "installation receipt {} is not a protected bounded file",
                        path.display()
                    ));
                }
                let mut options = OpenOptions::new();
                options
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
                let file = options.open(&path).map_err(|error| {
                    format!("open installation receipt {}: {error}", path.display())
                })?;
                let opened = file.metadata().map_err(|error| {
                    format!("inspect installation receipt {}: {error}", path.display())
                })?;
                if named.dev() != opened.dev() || named.ino() != opened.ino() || opened.nlink() != 1
                {
                    return Err("installation receipt changed while it was opened".into());
                }
                let mut bytes = Vec::new();
                file.take(MAX_INSTALL_RECEIPT_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|error| {
                        format!("read installation receipt {}: {error}", path.display())
                    })?;
                if bytes.len() as u64 > MAX_INSTALL_RECEIPT_BYTES {
                    return Err("installation receipt exceeds its byte limit".into());
                }
                let after = fs::symlink_metadata(&path).map_err(|error| {
                    format!("recheck installation receipt {}: {error}", path.display())
                })?;
                if after.dev() != named.dev()
                    || after.ino() != named.ino()
                    || after.len() != named.len()
                    || after.mtime() != named.mtime()
                    || after.mtime_nsec() != named.mtime_nsec()
                    || after.ctime() != named.ctime()
                    || after.ctime_nsec() != named.ctime_nsec()
                {
                    return Err("installation receipt changed while it was read".into());
                }
                let receipt: InstallReceipt = serde_json::from_slice(&bytes).map_err(|error| {
                    format!("parse installation receipt {}: {error}", path.display())
                })?;
                receipt.validate().map_err(|error| error.to_string())?;
                if path != receipt.managed_root.join(INSTALL_RECEIPT_FILENAME)
                    || fs::canonicalize(&receipt.install_dir).ok().as_deref()
                        != Some(receipt.install_dir.as_path())
                    || fs::canonicalize(&receipt.managed_root).ok().as_deref()
                        != Some(receipt.managed_root.as_path())
                {
                    return Err(
                        "installation receipt is not rooted at its declared install directory"
                            .into(),
                    );
                }
                return Ok(Some(receipt));
            }
        }
    }

    let managed_marker = std::ffi::OsStr::new(".aethyme-managed");
    let mentions_managed_root =
        [original_executable, resolved_executable]
            .into_iter()
            .any(|path| {
                path.components()
                    .any(|component| component.as_os_str() == managed_marker)
                    || path.parent().is_some_and(|parent| {
                        fs::symlink_metadata(parent.join(".aethyme-managed")).is_ok()
                    })
            });
    if mentions_managed_root {
        return Err(
            "executable is inside a managed runtime but its installation receipt is missing".into(),
        );
    }
    Ok(None)
}
