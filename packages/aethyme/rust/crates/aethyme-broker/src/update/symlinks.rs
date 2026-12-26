//! Public links and atomic symlink replacement.

use super::*;

pub(super) fn ensure_public_links(receipt: &InstallReceipt) -> Result<(), String> {
    atomic_symlink(
        Path::new(".aethyme-managed/current/aethyme"),
        &receipt.router_path,
    )
    .map_err(|error| error.to_string())?;
    atomic_symlink(
        Path::new(".aethyme-managed/current/aethyme-engine-cli"),
        &receipt.engine_path,
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn atomic_symlink(
    target: &Path,
    destination: &Path,
) -> Result<SelectorLink, AtomicSymlinkError> {
    atomic_symlink_with_sync(target, destination, sync_directory)
}

pub(super) fn atomic_symlink_with_sync(
    target: &Path,
    destination: &Path,
    sync: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<SelectorLink, AtomicSymlinkError> {
    let parent = destination.parent().ok_or_else(|| AtomicSymlinkError {
        message: format!("{} has no parent", destination.display()),
        published: None,
    })?;
    fs::create_dir_all(parent).map_err(|error| AtomicSymlinkError {
        message: format!("create {}: {error}", parent.display()),
        published: None,
    })?;
    let name = destination
        .file_name()
        .ok_or_else(|| AtomicSymlinkError {
            message: format!("{} has no filename", destination.display()),
            published: None,
        })?
        .to_string_lossy();
    let temporary = parent.join(format!(
        ".{name}.new-{}-{}",
        std::process::id(),
        now_unix_ms()
    ));
    std::os::unix::fs::symlink(target, &temporary).map_err(|error| AtomicSymlinkError {
        message: format!("create symlink {}: {error}", temporary.display()),
        published: None,
    })?;
    let metadata = match fs::symlink_metadata(&temporary) {
        Ok(metadata) => metadata,
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            return Err(AtomicSymlinkError {
                message: format!("inspect staged symlink {}: {error}", temporary.display()),
                published: None,
            });
        }
    };
    let staged_device = metadata.dev();
    let staged_inode = metadata.ino();
    if let Err(error) = fs::rename(&temporary, destination) {
        let _ = fs::remove_file(&temporary);
        return Err(AtomicSymlinkError {
            message: format!("activate symlink {}: {error}", destination.display()),
            published: None,
        });
    }
    let published = match read_selector_link(destination) {
        Ok(Some(published))
            if published.device == staged_device
                && published.inode == staged_inode
                && published.target.as_path() == target =>
        {
            published
        }
        Ok(_) => {
            return Err(AtomicSymlinkError {
                message: format!(
                    "selector {} changed before its published identity could be confirmed",
                    destination.display()
                ),
                published: None,
            });
        }
        Err(error) => {
            return Err(AtomicSymlinkError {
                message: format!(
                    "symlink was renamed to {}, but its published identity could not be confirmed; no rollback was attempted: {error}",
                    destination.display()
                ),
                published: None,
            });
        }
    };
    sync(parent).map_err(|error| AtomicSymlinkError {
        message: format!("sync activated symlink {}: {error}", destination.display()),
        published: Some(published.clone()),
    })?;
    Ok(published)
}

/// Recover the previous rollback target only while the link is still ours.
pub(super) fn restore_fallback(
    receipt: &InstallReceipt,
    published: &SelectorLink,
    prior: Option<&SelectorLink>,
) -> Result<(), String> {
    let path = &receipt.previous_link;
    if read_selector_link(path)?.as_ref() != Some(published) {
        return Err("another writer changed the rollback selector".into());
    }
    if let Some(link) = prior {
        atomic_symlink(&link.target, path).map_err(|error| error.to_string())?;
    } else {
        fs::remove_file(path).map_err(|error| format!("remove {}: {error}", path.display()))?;
        sync_directory(&receipt.managed_root)?;
    }
    Ok(())
}
