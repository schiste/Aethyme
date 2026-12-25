//! Whether a row still names what was moved.

use super::*;

/// What the broker recorded about one trash entry when it moved a checkout
/// in: the directory's identity, its session, and failed deletions so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TrashRow {
    pub(crate) device: u64,
    pub(crate) inode: u64,
    pub(crate) session_id: i64,
    #[serde(default)]
    pub(crate) failures: u32,
    /// Written before the rename (with the source directory's identity,
    /// which a same-volume rename keeps) and cleared when the mover confirms
    /// it. The deleter never deletes a pending row's entry while its creator
    /// may still run: only once the creator is proven gone and the entry
    /// still matches the recorded identity is it confirmed.
    #[serde(default)]
    pub(crate) pending: bool,
    /// The process that wrote the row, and when it started (epoch ms; 0 when
    /// unknown, which never confirms a pending row on its own).
    #[serde(default)]
    pub(crate) creator_pid: i64,
    #[serde(default)]
    pub(crate) creator_started_ms: i64,
    /// The entry is a regenerable directory stripped out of a checkout that
    /// is still in place, not the checkout itself: it never proves the
    /// session's checkout gone (`checkout_proven_trashed`), and its bytes
    /// count as freed by strip.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) stripped: bool,
    /// The entry is a session scratch directory
    /// ([`crate::session_scratch`]), moved in from the pool's scratch
    /// container. Always recorded with `stripped` set too (it is not the
    /// checkout); its bytes are counted as scratch, not as strip.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) scratch: bool,
    /// The entry is a submit verification worktree
    /// ([`move_verification_worktree_to_trash`]). Always recorded with
    /// `stripped` set too (it is not the session's checkout); its bytes are
    /// counted as neither strip nor scratch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) verification: bool,
    /// Set while a confirmed entry is present but no longer has the
    /// recorded identity (and why), by the deleter's look or the sweep's
    /// reconcile; cleared once it matches again, or when a remount rebind
    /// ([`rebind_rows`]) records the device it is on now. Also set on a
    /// pending row whose creator is gone and whose entry has the recorded
    /// inode on another device but cannot be rebound: kept, not dropped.
    /// Such an entry is never deleted and is not part of the deletable
    /// backlog ([`TrashBacklog::deletable`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) identity_mismatch: Option<IdentityMismatch>,
    /// The checkout was moved in although the environments bound to it
    /// could not be destroyed (a retirement past its deadline): they are
    /// reaped later by `Lifecycle::sweep_orphans`, which destroys every
    /// environment whose `worktree_root` no longer exists.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) environments_pending: bool,
}

/// Why a trash entry that exists no longer has the identity the broker
/// recorded for it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum IdentityMismatch {
    /// The recorded inode number on another device: typically the volume
    /// was mounted again and given a new device number.
    DeviceChanged,
    /// Another inode.
    InodeChanged,
    /// Not a real directory (a file or a symbolic link).
    NotADirectory,
}

impl IdentityMismatch {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::DeviceChanged => "device_changed",
            Self::InodeChanged => "inode_changed",
            Self::NotADirectory => "not_a_directory",
        }
    }
}

/// How the entry `stat` (looked up without following a link) differs from
/// what `row` recorded; `None` when it is the recorded directory.
pub(crate) fn identity_mismatch(stat: &libc::stat, row: &TrashRow) -> Option<IdentityMismatch> {
    #[allow(clippy::unnecessary_cast)]
    let (device, inode) = (stat.st_dev as u64, stat.st_ino as u64);
    if !is_directory(stat) {
        Some(IdentityMismatch::NotADirectory)
    } else if (device, inode) == (row.device, row.inode) {
        None
    } else if inode == row.inode {
        Some(IdentityMismatch::DeviceChanged)
    } else {
        Some(IdentityMismatch::InodeChanged)
    }
}

/// This process's id and start time (epoch ms, whole seconds; 0 when
/// unknown).
///
/// The start is read for this process alone
/// ([`crate::session_holder::own_start_epoch_ms`]): a sandboxed command is
/// refused the whole-table listing (`KERN_PROC_ALL` and `ps`), and a table's
/// start text only parses in the C locale's words, so reading it through a
/// snapshot recorded 0 for most moves, rows only a day-old reconcile could
/// confirm. The snapshot stays the fallback. Either way the number is the one
/// [`crate::session_holder::ProcessTable::start_epoch_ms`] reads for this
/// process later, which is what proves it gone.
pub(crate) fn this_process_identity() -> (i64, i64) {
    let pid = i64::from(std::process::id());
    let started = match crate::session_holder::own_start_epoch_ms() {
        Some(started) => {
            crate::phase_telemetry::add("trash_creator_start_direct", Duration::ZERO);
            started
        }
        None => match crate::session_holder::ProcessTable::snapshot()
            .and_then(|table| table.start_epoch_ms(pid))
        {
            Some(started) => {
                crate::phase_telemetry::add("trash_creator_start_from_table", Duration::ZERO);
                started
            }
            None => {
                crate::phase_telemetry::add("trash_creator_start_unknown", Duration::ZERO);
                0
            }
        },
    };
    (pid, started)
}

/// Whether the creator recorded in `row` is proven gone: `table` lists no
/// process with its pid, or the one listed provably started at another
/// time. An unknown start time, a listed start that cannot be read, or no
/// table proves nothing.
pub(super) fn creator_gone(
    row: &TrashRow,
    table: Option<&crate::session_holder::ProcessTable>,
) -> bool {
    table.is_some_and(|table| table.proves_gone(row.creator_pid, row.creator_started_ms))
}
