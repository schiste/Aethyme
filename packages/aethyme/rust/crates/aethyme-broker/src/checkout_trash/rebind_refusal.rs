//! Why a row is not rebound after a remount.

use super::*;

/// Why a trash row recorded on another device than its trash's current one
/// was not rebound to it ([`rebind_rows`]). Each names a counter
/// (`checkout_trash_rebind_refused_<cause>`) and never a path or an id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RebindRefusal {
    /// The trash is not a real directory, not owned by this user, open to
    /// group or others, or without the broker's marker.
    TrashUnverified,
    /// The entry name is not a broker entry name for the row's session.
    NameNotForSession,
    /// No entry by that name.
    EntryMissing,
    /// The entry could not be looked at.
    EntryUnreadable,
    /// The entry is not a real directory.
    NotADirectory,
    /// The entry is on another device than the trash (a mount point).
    EntryOnOtherDevice,
    /// The entry has another inode than recorded: another directory.
    InodeChanged,
}

impl RebindRefusal {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::TrashUnverified => "trash_unverified",
            Self::NameNotForSession => "name_not_for_session",
            Self::EntryMissing => "entry_missing",
            Self::EntryUnreadable => "entry_unreadable",
            Self::NotADirectory => "not_a_directory",
            Self::EntryOnOtherDevice => "entry_on_other_device",
            Self::InodeChanged => "inode_changed",
        }
    }

    pub(super) const fn counter(self) -> &'static str {
        match self {
            Self::TrashUnverified => "checkout_trash_rebind_refused_trash_unverified",
            Self::NameNotForSession => "checkout_trash_rebind_refused_name_not_for_session",
            Self::EntryMissing => "checkout_trash_rebind_refused_entry_missing",
            Self::EntryUnreadable => "checkout_trash_rebind_refused_entry_unreadable",
            Self::NotADirectory => "checkout_trash_rebind_refused_not_a_directory",
            Self::EntryOnOtherDevice => "checkout_trash_rebind_refused_entry_on_other_device",
            Self::InodeChanged => "checkout_trash_rebind_refused_inode_changed",
        }
    }
}
