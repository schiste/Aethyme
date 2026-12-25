//! The kind a directory listing gave an entry.

use super::*;

/// An entry's type as the directory listing reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ListedKind {
    Directory,
    /// A regular file, symlink or special node.
    NonDirectory,
    /// `DT_UNKNOWN` (or the listing type is not used): classify by
    /// `fstatat`.
    Unknown,
}

pub(super) fn listed_kind(d_type: u8) -> ListedKind {
    match d_type {
        libc::DT_DIR => ListedKind::Directory,
        libc::DT_UNKNOWN => ListedKind::Unknown,
        _ => ListedKind::NonDirectory,
    }
}

#[cfg(test)]
thread_local! {
    /// Test seam: report every listed entry as this kind, as a
    /// filesystem without `d_type` (or a lying one) would.
    pub(in super::super) static FORCE_LISTED_KIND: std::cell::Cell<Option<ListedKind>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(not(test))]
pub(super) fn effective_listed_kind(listed: ListedKind) -> ListedKind {
    listed
}

#[cfg(test)]
pub(super) fn effective_listed_kind(listed: ListedKind) -> ListedKind {
    FORCE_LISTED_KIND
        .with(std::cell::Cell::get)
        .unwrap_or(listed)
}
