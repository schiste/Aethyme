//! What a scratch container still holds.

use super::*;

/// Whether `container` (a pool's scratch container, not followed if a link)
/// holds nothing but the broker's marker, its finished-run signals and
/// scratch-named real directories: the broker's own state, removed with its
/// sessions.
pub(crate) fn container_holds_only_scratch(container: &Path) -> bool {
    let Ok(listing) = std::fs::read_dir(container) else {
        return false;
    };
    std::fs::symlink_metadata(container).is_ok_and(|metadata| metadata.is_dir())
        && listing.flatten().all(|entry| {
            let kind = entry.file_type().ok();
            match entry.file_name().to_str() {
                Some(SCRATCH_MARKER) => kind.is_some_and(|kind| kind.is_file()),
                Some(name) if finished_signal_entry(name).is_some() => {
                    kind.is_some_and(|kind| kind.is_file())
                }
                Some(name) => is_entry_name(name) && kind.is_some_and(|kind| kind.is_dir()),
                None => false,
            }
        })
}

/// Whether `container` holds any entry besides the broker's marker and its
/// finished-run signals.
pub(crate) fn container_has_entries(container: &Path) -> bool {
    // An unreadable container counts as holding entries: nothing is removed.
    match std::fs::read_dir(container) {
        Ok(listing) => listing.flatten().any(|entry| {
            let name = entry.file_name();
            name != SCRATCH_MARKER
                && name
                    .to_str()
                    .is_none_or(|name| finished_signal_entry(name).is_none())
        }),
        Err(_) => true,
    }
}

/// Names in the container of `pool` that are not recorded (`recorded` holds
/// the recorded entry names), at most `limit`. Left alone, only counted.
#[cfg(test)]
pub(crate) fn unrecorded_entries(
    pool: &Path,
    recorded: &std::collections::BTreeSet<String>,
    limit: usize,
) -> Vec<String> {
    unrecorded_in(&list_container(pool), recorded, limit)
}

/// [`unrecorded_entries`] from a listing already taken.
pub(crate) fn unrecorded_in(
    listing: &ContainerListing,
    recorded: &std::collections::BTreeSet<String>,
    limit: usize,
) -> Vec<String> {
    listing
        .entries
        .iter()
        .filter(|name| !recorded.contains(*name))
        .take(limit)
        .cloned()
        .collect()
}
