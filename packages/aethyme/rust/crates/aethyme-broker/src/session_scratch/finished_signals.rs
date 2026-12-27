//! Signalling finished runs and listing containers.

use super::*;

/// Signal that the scratch directory `scratch` has a new finished-run marker:
/// create (or leave) the empty file `.aethyme-finished.<entry>` beside it in
/// its container, never following a link. Written after the marker, so a
/// retirement pass that consumes the signal before listing the done
/// container sees the marker. `None` when `scratch` is not a scratch entry
/// inside a scratch container (nothing to signal); `Some(false)` when the
/// file could not be made (the pass's periodic full listing still finds the
/// marker).
pub(crate) fn signal_finished_run(scratch: &Path) -> Option<bool> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let container = scratch.parent()?;
    let entry = scratch.file_name()?.to_str()?;
    if container.file_name() != Some(SCRATCH_CONTAINER.as_ref()) || !is_entry_name(entry) {
        return None;
    }
    Some(
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(container.join(format!("{FINISHED_SIGNAL_PREFIX}{entry}")))
            .is_ok(),
    )
}

/// One listing of a pool's scratch container.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ContainerListing {
    /// Every name but the broker's bookkeeping (the marker and the signals).
    pub(crate) entries: Vec<String>,
    /// The scratch entries a finished-run signal names.
    pub(crate) signals: Vec<String>,
}

/// List `pool`'s scratch container once, by path: its entries and its
/// finished-run signals. Empty when there is no readable container.
pub(crate) fn list_container(pool: &Path) -> ContainerListing {
    read_container(pool).unwrap_or_default()
}

/// [`list_container`], `None` when the container cannot be read.
pub(super) fn read_container(pool: &Path) -> Option<ContainerListing> {
    let mut listing = ContainerListing::default();
    let names = std::fs::read_dir(pool.join(SCRATCH_CONTAINER)).ok()?;
    for name in names
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
    {
        if name == SCRATCH_MARKER {
            continue;
        }
        match finished_signal_entry(&name) {
            Some(entry) => listing.signals.push(entry.to_owned()),
            None => listing.entries.push(name),
        }
    }
    Some(listing)
}
