//! The selector link of the current version.

use super::*;

impl std::fmt::Display for AtomicSymlinkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

pub(super) fn read_selector_link(path: &Path) -> Result<Option<SelectorLink>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("inspect selector {}: {error}", path.display())),
    };
    if !metadata.file_type().is_symlink() {
        return Err(format!(
            "selector {} is not a symlink; refusing to replace it",
            path.display()
        ));
    }
    let target = fs::read_link(path)
        .map_err(|error| format!("read selector {}: {error}", path.display()))?;
    let after = fs::symlink_metadata(path)
        .map_err(|error| format!("recheck selector {}: {error}", path.display()))?;
    if after.dev() != metadata.dev()
        || after.ino() != metadata.ino()
        || after.ctime() != metadata.ctime()
        || after.ctime_nsec() != metadata.ctime_nsec()
        || !after.file_type().is_symlink()
    {
        return Err(format!(
            "selector {} changed while it was being inspected",
            path.display()
        ));
    }
    Ok(Some(SelectorLink {
        target,
        device: metadata.dev(),
        inode: metadata.ino(),
        ctime_seconds: metadata.ctime(),
        ctime_nanoseconds: metadata.ctime_nsec(),
    }))
}

pub(super) fn publish_current_selector(
    receipt: &InstallReceipt,
    update_lock: &RuntimeUpdateLock,
    target: &Path,
    old_selector: Option<&SelectorLink>,
    publish: impl FnOnce() -> Result<SelectorLink, AtomicSymlinkError>,
) -> Result<SelectorLink, String> {
    let current = read_selector_link(&receipt.current_link)?;
    if current.as_ref() != old_selector {
        return Err(format!(
            "current selector {} changed before activation; refusing to replace it",
            receipt.current_link.display()
        ));
    }
    match publish() {
        Ok(published) => Ok(published),
        Err(error) => {
            let Some(published) = error.published.as_ref() else {
                return Err(error.to_string());
            };
            let recovery =
                restore_selector_if_still_owned(receipt, update_lock, published, old_selector);
            Err(format!(
                "activate selector {} to {}: {}; {recovery}",
                receipt.current_link.display(),
                target.display(),
                error
            ))
        }
    }
}

pub(super) fn restore_selector_if_still_owned(
    receipt: &InstallReceipt,
    _update_lock: &RuntimeUpdateLock,
    published: &SelectorLink,
    old_selector: Option<&SelectorLink>,
) -> String {
    match read_selector_link(&receipt.current_link) {
        Ok(Some(current)) if &current == published => {}
        Ok(Some(_)) => {
            return "rollback skipped because another writer replaced the current selector".into();
        }
        Ok(None) => {
            return "rollback skipped because the current selector is already absent".into();
        }
        Err(error) => {
            return format!(
                "rollback skipped because the current selector cannot be checked: {error}"
            );
        }
    }

    if let Some(previous) = old_selector {
        match atomic_symlink(&previous.target, &receipt.current_link) {
            Ok(_) => format!("restored previous selector {}", previous.target.display()),
            Err(error) => match read_selector_link(&receipt.current_link) {
                Ok(Some(current)) if current.target == previous.target => format!(
                    "selector points to previous target {}, but rollback durability is uncertain: {error}",
                    previous.target.display()
                ),
                _ => format!("rollback to previous selector failed: {error}"),
            },
        }
    } else {
        "rollback skipped because no previous selector existed; the newly published selector remains active".into()
    }
}
